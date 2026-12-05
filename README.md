# cauldron

![cauldron](docs/images/cauldron.png)

![cauldron teaser](docs/images/teaser.gif)

cauldron is a workspace for building software with coding agents. You don't
manage the agents one at a time. You dump what you know, what you want and what
you think of the result into one place. The questions and actions that come back
are sorted into the areas of the project they belong to.

Home: [github.com/broomstick-ai/cauldron](https://github.com/broomstick-ai/cauldron).
Developer: [samhaaf](https://github.com/samhaaf).

This is an early release. Some parts are working today and some are still
on the roadmap, and this README labels each one. [What is in this
release](#what-is-in-this-release) has the details.

## The picture

- **A cauldron is a project's knowledge store.** You keep one for each part
  of your mind: one for a big project, another for work, another for your
  family. They don't mix with each other: each has its own soup, its own
  dumps and its own history, private to you.
- **Cauldrons live in an environment, and you use `prod`.** An environment
  is an installed copy of the services (its own supervisor, data and
  versions); the installer makes `prod`, and your cauldrons go there. Other
  environments (`dev`, for example) are for developing cauldron itself. Name
  your cauldrons after what they hold; `prod` names the environment.
- **The soup is a knowledge graph.** Everything a cauldron knows goes into
  one typed graph, with structure, regions and discoverability, so agents
  can find context without having it pasted in again. You can write into it
  and read it today, from a shell and from Claude Code (see [From install to
  a working session](#from-install-to-a-working-session)). From 0.1.10 a
  ripple turns one dump into records when you ask (`cauldron ripples run`),
  and from 0.1.12 on its own, for a cauldron whose owner turned that on
  (`cauldron ripples on`; off by default; see [Who may act for the
  owner](#who-may-act-for-the-owner)).
- **The surface is your view into the cauldron.** You dump ideas, feedback
  and half-formed thoughts into it. You collect text, pastes and references in the
  **bucket** and **dump** it onto the surface. Every dump is recorded in the
  **Ledger**, the cauldron's history of what came in and what ran.
- **Clusters are user-defined regions of the soup.** You name a cluster and
  describe in your own words what belongs in it; that description is its
  boundary. Each cluster gathers its own questions, actions, directives,
  constraints, objectives and milestones. Clusters can be nested: a cluster
  can sit inside another.
- **Ripples are short-lived agents that ripple out from your brain dumps,
  curate the soup and complete your tasks.** (0.1.10 has the first one, run
  by hand on one dump at a time; see [Ripples, by hand](#ripples-by-hand).
  From 0.1.12 it can also run on its own, for a cauldron whose owner turned
  that on; see [Ripples on their own](#ripples-on-their-own). The other
  ripples come later; see [ROADMAP.md](ROADMAP.md).)

## Why

Most of the time we no longer read the code our agents write. What we need
from the tooling has changed:

- **long-term consistency**, so that decisions made weeks ago still hold;
- **efficient context retrieval**, so that an agent starts with what it needs
  and nothing else;
- **knowledge organisation**, so that what you know is findable later;
- **task execution**, so that work moves without you supervising each step;
- **one interface**, where every question an agent has and every action a
  human must take (such as "set up this API key") rolls up into its cluster,
  instead of stalling in a chat window.

The goal is the simplest, strongest user experience for vibe coding. It runs
on brain dumps. You can always look underneath to see what is going on, but
the focus is design and intent, not the agents' output.

- **Questions wait at the cluster.** When an agent has a question for you, it
  waits in the cluster it belongs to. When you answer it, the tasks downstream
  of it resume.
- **Human actions wait there too.** When an agent needs a person for
  something ("go set up this API key"), an action waits at that cluster. Do
  it, and the tasks downstream of it resume.
- **The Ledger shows what happened beneath the surface:** every dump, and the
  chain of actions that resulted from it.

In this release, questions and actions already appear at their cluster, and
the Ledger is a time-ordered list of dumps, newest first, each expanding into
its phases and the work under it. Agents raising questions and actions, and
tasks resuming when they are answered, arrive with ripples, coming in 0.2.0
(see [ROADMAP.md](ROADMAP.md)).

## What holds it up

cauldron is built on **threads**, an engine (a daemon) that owns every agent
conversation and load-balances those conversations across a pool of Claude
Code accounts, so you make full use of your weekly limits:

- **Placement on every turn.** Each turn runs on an account that is under its
  limits. The limits are re-estimated continuously from observed usage, so
  the pool's weekly limits get used across all accounts instead of one
  account running dry while another sits idle. A turn that cannot be placed
  waits. It is never dropped.
- **Budgets.** A budget is a named meter that any set of threads can share. It
  covers the session and weekly limits as percentages, plus a dollar amount,
  and it applies to the accounts you name for it. One budget can cover one
  project, one account or the whole pool. That lets some work run continuously
  on a small slice while higher-priority work gets first call.

In this release, budgets are set through the threads daemon's API. Setting a
budget per cauldron from the UI is on the roadmap.

## Separate cauldrons for separate parts of your life

Keep one big soup per project, separate from the one for your work and the one
for your family. They don't mix: each cauldron's data is its own, under
`~/.cauldron/data/prod/cauldrons/<name>/`, and only you can read it (its
directories are mode 0700 and its files 0600; a cauldron made by 0.1.7 or
earlier is set so by its next write).

## What is in this release

The release is the workspace version (`version` in the top-level
`Cargo.toml`, the same in the plugin's `plugin.json`), and
[CHANGELOG.md](CHANGELOG.md) lists every change, newest first. On top of the V1 interface (two tab bars,
a first-run screen, the Ledger, the account pool, secret human actions and
`cauldron ctl`, from 0.1.2 and 0.1.3), the releases since made a cauldron's
soup a knowledge graph you use from Claude Code, and then let a ripple turn
your dumps into records:

- 0.1.4 and 0.1.5: the published soup schema, `cauldron create` and `list`,
  the `cauldron soup` verbs, `cauldron link`, and the Claude Code plugin with
  its curator.
- 0.1.6: the MCP door, a service through which Claude Code sessions read,
  search and write the cauldrons you grant to them.
- 0.1.7: dumps, raw text or a whole session transcript kept in a cauldron.
- 0.1.8: curating a dump into records (`/cauldron:curate-dump`), `cauldron
  rename` and `remove`, the plugin installed from GitHub, an upgrade that
  brings up the MCP service or moves it to the new build, a cauldron's data
  private to you, and fixes filed as issues.
- 0.1.9: removing one dump for good (`cauldron soup dump-remove`), and the
  MCP service hardened.
- 0.1.10: the first ripple, run by hand: `cauldron ripples run` turns one
  dump into unreviewed records ([Ripples, by hand](#ripples-by-hand)).
- 0.1.11: local inference on this machine for the dump ripple,
  with nothing leaving it.
- 0.1.12: automatic ripples, turned on per cauldron by its owner and off by
  default ([Ripples on their own](#ripples-on-their-own)).
- 0.1.13: the review queue: see what a ripple wrote, grouped by dump, and
  approve or reject it in bulk at a terminal ([Reviewing a ripple's
  records](#reviewing-a-ripples-records)).
- 0.1.14: region locks: a ripple holds the few regions its dump clearly
  points at while it thinks, and the regions its records go into while it
  writes them, so you and your sessions write everywhere else meanwhile
  ([Region locks](#region-locks)).
- 0.1.15: prebuilt binaries for Apple silicon, installed with no Rust
  toolchain ([Install](#install)); a plugin MCP launcher that finds
  `cauldron` without the `PATH` Claude Code was started with; and
  `cauldron soup import-corpus`, which brings records in the older corpus
  format into a cauldron's soup ([Records in the older corpus
  format](#records-in-the-older-corpus-format)).
- 0.1.16: clusters claim regions: a cluster, an area of the surface with a
  name and a boundary, claims the regions of a cauldron's soup it covers
  (`soup_claim`, `cauldron soup claim`); `import-corpus` brings an older
  corpus's clusters in with their claims; and `soup_changes` can wait for
  the next change ([Clusters and claims](#clusters-and-claims)).
- 0.1.17: every tool answers when called as the consumer's interface
  table writes it (`soup_link {from, kind, to}`); an MCP server
  for one cauldron, pinned with `cauldron mcp stdio --cauldron` and written
  out by `cauldron mcp config`; a wrong edge or citation fixed on the record
  itself (`soup_unlink`, `soup_cite`, and `cauldron soup link | unlink |
  cite`); who may act for the owner: granting, approving and turning
  automatic ripples on stay the owner's acts at a terminal by default, and
  the owner can let agents do them (`cauldron owner-acts`), each act
  recorded with who did it ([Who may act for the
  owner](#who-may-act-for-the-owner)); local inference on a prebuilt
  install: the bundle carries the `inference` and `ripples` services,
  `cauldron inference models pull` fetches one of the two measured models
  when you ask, and `cauldron inference status` says what is still missing
  ([Local inference](#local-inference)); and two fixes, to reads of a quiet
  threads store and to the plugin launcher in a subdirectory.
- 0.1.18: installing and upgrading from a prebuilt bundle (issues #30 to
  #35): `install --replace-running` moves the threads daemon to the new
  build as it does the MCP service; account login runs on macOS's own bash
  and says where it stalled; an account is named by its email address; and
  text can be selected and copied on every surface of the terminal
  interface ([Known limitations](#known-limitations)).
- 0.1.19: merging cauldrons (issue #9): `cauldron merge <source> --into
  <target>` copies one cauldron's soup and dumps into another, all or
  nothing, with the plan printed first, nothing carried twice, each review
  decision carried only as far as the source's own history records it, a
  size ceiling, a snapshot and `cauldron merge --undo`, and a way out of
  every cut ([Merging cauldrons](#merging-cauldrons)).
- 0.1.20: user-defined grammars (ontologies, issue #28): a cauldron holds
  grammars you write beside its built-in ones, each registered as a new
  pool by `cauldron soup grammar add` (an owner act), its records written
  and read through the same CLI verbs and MCP tools, checked against the
  spine's record of the pool at every open, with `rebind` and `remove` for
  the ways a pool file goes wrong, and `soup get --edges-in` for what
  points at a record ([Grammars and pools](#grammars-and-pools-ontologies)).
- 0.1.21: the change feed's kept history (`soup_changes` `start` and
  `detail`, issue #7), a Summary tab in the terminal interface (issue #11),
  the account login run by the terminal interface in your own session
  (issue #30), `soup_put` while the `mcp` service is stopped (issue #10),
  the threads daemon on a large store, and test suites that never reach
  your keychain ([The Summary tab](#the-summary-tab)).
- 0.1.22: the interface release (issue #29): a cauldron's Threads tab lists
  that cauldron's threads, however many, and starts new ones there, choosing
  where each runs and its model; one tab bar, with the settings pages under
  Settings; the Cauldron tab shows the environment's soups, read-only; and
  the threads daemon no longer stalls when a burst overflows a slow
  interface.
- 0.1.23: the installer compares versions: it names a fresh install, an
  upgrade, a reinstall or a downgrade, and refuses a downgrade (or an
  installed build it cannot name) unless `--allow-downgrade` is given.
- 0.1.24: versions for a user grammar (issue #28): a grammar you defined
  can have a second version that adds, renames and retires names; older
  records stay readable, and merge and undo work across versions. A second
  version is permanent for that soup: 0.1.23 and earlier can no longer
  write to it.
- 0.1.25: notes only: what stopping a turn stops (issue #13), what to do
  with records drawn from a removed dump (issue #26), and two corrections
  of earlier notes.
- 0.1.26: threads on local inference: a thread runs on this Mac, on a
  model the `inference` service registered, with no Claude account, its
  tools in a deny-by-default sandbox; the threads daemon's door needs a
  key. Going back to an older release leaves local threads refused there.
- 0.1.27: an interface holding the door key connects to a threads daemon
  that still lets clients in without the key, once that daemon proves it
  holds the same key; a daemon that cannot prove it is refused.

cauldron has three parts:

- **`cauldron`**, a command-line supervisor. It keeps each environment's
  services running under launchd (one supervisor per environment) and opens
  the terminal UI (`cauldron`, or `cauldron tui`).
- **`threads`**, the daemon described above.
- **`tui`**, the terminal UI. `cauldron` opens it.

All three are written in Rust. The repository also carries shell and Python
helper scripts, and an older Python client for the threads daemon. cauldron
runs on **macOS only** for now, and it is licensed under **Apache-2.0**.

**Working now:** environments; one tab bar (Cauldron, Threads, Status,
Settings, Summary), with a Settings bar under it while a settings page is
shown (This cauldron, Permissions, TUI, Devices, Providers, Accounts); the
Summary tab (F10), where each cauldron of the environment stands, read-only
(see [The Summary tab](#the-summary-tab)); a first-run screen that makes your first
cauldron; the cluster sidebar, with cluster creation from a boundary you
write; cluster tabs for questions, actions, tasks, nodes, status and details;
the bucket, and dumps, each of which is saved; the Threads tab, which shows
each environment's threads pinned or recent, read live from its threads
daemon, and starts new ones; the Ledger, a time-ordered event flow of the environment's own dumps;
Status → Tokens, the real account pool and its usage pressure; Config →
Accounts, the threads daemon's accounts, each named by its email address (from 0.1.18 shown in full), with login from
the face and each account switched on or off per cauldron; secret human
actions, typed into a masked input and routed to an env file or the macOS
keychain; the threads face, with persistent Claude Code conversations on the
account pool; `cauldron ctl`, which sends a dump, prints one frame of the
face or reads one soup node from the command line; the `cauldron-build`
demo environment (see below); and a cauldron's soup and dumps from the shell
and from Claude Code (see [From install to a working
session](#from-install-to-a-working-session)).

**Not yet:** the rest of the ripples. In the design, a dump sets off
**ripples**: agents that read it, update the soup, and turn it into tasks,
questions and actions. Today there is one, the dump ripple, which turns a
dump into records: you run it by hand (`cauldron ripples run`, from
0.1.10), or, from 0.1.12, it runs on its own for a cauldron whose owner
turned that on (`cauldron ripples on`; off by default, see [Ripples on
their own](#ripples-on-their-own)); or you curate a dump into the soup with
`/cauldron:curate-dump`. Questions and actions appear in the UI, but they
come from the environment's data or the demo data. See
[ROADMAP.md](ROADMAP.md).

## Requirements

- **macOS only.** The supervisor runs on launchd and its binaries are signed
  with `codesign`. Linux and Windows are not supported.
- **For the prebuilt install:** an Apple silicon (arm64) Mac. Nothing else:
  no Rust toolchain, no Xcode tools.
- **To build from source:** a Rust toolchain, installed with
  [rustup](https://rustup.rs) (stable, edition 2021), plus the Xcode Command
  Line Tools (`xcode-select --install`).
- **Claude Code**, installed (`claude` on your `PATH`). The threads daemon
  runs your agents through it. It must be logged in only for threads on Claude
  models: a thread on local inference needs no Claude account and no login (see
  [Local threads](#local-threads)).
- **Development platforms.** macOS (Apple silicon or Intel) is the one
  supported platform for developing cauldron: building, running and testing
  it. On Linux the whole workspace and its tests compile
  (`cargo check --workspace --tests`, needing a C compiler, `pkg-config` and
  OpenSSL's headers, as `libssl-dev` provides), so you can work on code that
  is not macOS-specific, such as the terminal interface. What only macOS has
  does not work on Linux: the running image's signature is read only on
  macOS, and elsewhere its report says so; file flags do not exist on Linux
  and are skipped; launchd, `codesign` and the keychain (macOS's `security`
  command) fail when used, because the programs are not there. The tests
  that need file flags run only on macOS.
  The test suites are run on macOS only, so a test that fails on Linux may
  be one of these gaps rather than a bug in your change.

## Install

There are two ways in. **Use the prebuilt binaries** if you want to use
cauldron on an Apple silicon Mac; **build from source** if you work on
cauldron itself, or your Mac is an Intel one. Both give you the same
environment, service pins and supervisor, and run the same later steps. The
prebuilt install also keeps the bundle in `share/cauldron/releases/` and its
service and MCP tool declarations in `share/cauldron/` under your cauldron
root, and its `threads` keeps the bundle's ad-hoc signature.

### Prebuilt binaries (Apple silicon, no Rust toolchain)

From 0.1.15, each release on GitHub carries two files: the bundle
`cauldron-<version>-aarch64-apple-darwin.tar.gz` (the `cauldron` command, the
terminal UI, the `threads` daemon, the `mcp` service, from 0.1.17 the
`inference` and `ripples` services, their declarations and the installer)
and `SHA256SUMS`, its checksum. Download both with `curl`,
check the checksum, unpack, and install (the commands are for 0.1.27;
change the version for another release):

```sh
mkdir cauldron-download && cd cauldron-download
curl -fLO https://github.com/broomstick-ai/cauldron/releases/download/v0.1.27/cauldron-0.1.27-aarch64-apple-darwin.tar.gz
curl -fLO https://github.com/broomstick-ai/cauldron/releases/download/v0.1.27/SHA256SUMS
shasum -a 256 -c SHA256SUMS
tar -xzf cauldron-0.1.27-aarch64-apple-darwin.tar.gz
cauldron-0.1.27-aarch64-apple-darwin/install --prebuilt cauldron-0.1.27-aarch64-apple-darwin.tar.gz
```

`shasum -a 256 -c SHA256SUMS` must print `OK` for the tarball. The installer
checks it again itself: `--prebuilt <tarball>` reads the `SHA256SUMS` beside
the tarball, or takes the sum with `--sha256 <sum>`. From a clone of the
repository, `./scripts/install --prebuilt <url> --sha256 <sum>` downloads
the tarball itself (https only; a URL always needs `--sha256`). It refuses a
Mac that is not arm64 first. Before it unpacks anything, it refuses a tarball
whose sum does not match, and one with an entry outside its own directory (an
absolute path, `..`, or a link). It then unpacks the tarball into a scratch
directory, where every file must match the bundle's own checksum list and
every binary must be an arm64 executable carrying a valid signature; a
bundle that fails any of these is not installed. A download is cut off past
256 MiB. The bundle's own `install`, run without `--prebuilt`, says to pass
it the tarball. It needs no cargo, git or compiler. It places the
bundle in `~/.cauldron/share/cauldron/releases/<version>-<commit>/`, installs
`threads` and `mcp` from it as versions of their own (`cauldron build
<service> --artifact <image>`), keeps the `inference` and `ripples` images
there unpinned and unstarted (see [Local inference](#local-inference)), and
then does exactly what the from-source
install does below: makes `prod`, pins the services, puts the supervisor under
launchd, and prints the same closing lines. `--dry-run` checks a local tarball
and prints the plan without installing anything. To upgrade, run the new
release's install the same way with `--replace-running`: it moves both
`threads` and `mcp` to the new release's build (see **Upgrading** below).

**Which install this is, and going back** (from 0.1.23). Before it
installs anything, the prebuilt install reads what is installed in the
root, for every environment:
- each environment's `cauldron` binary in `~/.cauldron/bin`;
- the `threads` and `mcp` pins in each environment's `env.toml`.

Each piece is looked up in the release bundles kept under
`share/cauldron/releases/`, and the binary is also asked `cauldron
--version`. The newest piece decides, and the install says which this
is: `fresh install`, `upgrade 0.1.19 -> 0.1.20`, `same version
(reinstall)`, or `DOWNGRADE 0.1.20 -> 0.1.19`.
- When the pieces are at different releases, it names each one. An
  upgrade that stopped part-way can leave the services pinned at the new
  release and the binary at the old one; running the new release's
  install again finishes it ("completes a half-finished upgrade").
- An install for a new environment replaces files every environment
  reads: the declarations and account helpers under
  `share/cauldron/`. So an older bundle beside a newer environment is a
  downgrade of those shared files.

A downgrade is refused unless you pass `--allow-downgrade`; the refusal
prints the exact command. Going back re-pins `threads`, `mcp` and the
`cauldron` binary to the older build. The install deletes nothing the
newer release wrote, but the older build may not read all of it, and it
may be unable to write a store that a later release created or changed.
[CHANGELOG.md](CHANGELOG.md) says what each release changed; read the
entries after the version you are going back to.

Some installed pieces of the environment you install are not a release
the install can name. It calls these `UNKNOWN` and treats them as a
downgrade:
- a hand-built or from-source binary, or one changed since it was
  installed;
- a binary whose `--version` disagrees with the kept bundle its bytes
  match;
- a kept bundle that is not as it was shipped;
- a pin at a build no kept bundle names;
- another build under the bundle's own version number;
- a binary or `env.toml` that is a link, a FIFO, a device or a
  directory. These are never opened or followed, and every read has a
  time and size limit.

Such a piece in ANOTHER environment does not stop the install. Say you
keep a from-source `dev` environment beside a prebuilt `prod`: the
install names the `dev` piece on a `note` line as not compared, and
leaves it as it is. It does replace the declarations and account
helpers under `share/cauldron/` that `dev` reads too, and keeps their
previous copies as `.prev`.

The layout's own directories may be links: `~/.cauldron` itself,
`data` (for example, the store on another volume), `bin`, and
`share/cauldron/releases`. They are followed as cauldron follows them,
and the versions are read through them. A link at `data/<env>` is
refused, as cauldron itself refuses it. A link that leads nowhere, or
to a file, is refused before anything is written: no install can work
through it.

`--dry-run` gives the same answer and exit code, and writes nothing
under your home. A dry run of a URL downloads the bundle into a
temporary directory, which is removed when the run ends. The other way
back is `cauldron --env prod rollback threads` and `rollback mcp`, which
re-pin the builds that ran before the upgrade.

**Going back with an older release's installer (0.1.22 and earlier).**
Those installers are published and cannot be changed, and they compare
no versions. Run over a newer install, they say nothing about going
back:
- With `--replace-running`, the plan says `mcp is pinned at <newer
  build>, which is NOT this bundle's build`, then `re-pins it (upgrade)`.
  For `threads` it says `re-pinned, replacing that pin whatever it is
  (older, newer or hand-built)`. The run then re-pins both services, and
  installs its `cauldron`, at the older build.
- Without `--replace-running`, the services stay on the newer build, and
  the closing lines call that build "the old build" and say how "to
  upgrade it".

In those installers "upgrade" only means "another build". To know which
way you are going, compare `cauldron --version` with the version on the
bundle's `contents` line in the plan (`--dry-run` shows it), and read the
CHANGELOG before you go back.
`cauldron --version` names the release and the commit it was built from
(`cauldron 0.1.18 (012345678901)`), the commit shortened as every build
label in `cauldron status` shortens it.

**What "ad-hoc signed" means here.** Every binary in the bundle is signed
with `codesign --sign -`, an ad-hoc signature: it carries no developer
identity, and it is not notarised by Apple. An Apple silicon Mac runs no
unsigned code, so the signature is what lets the binaries run at all, and
`codesign --verify` (which the installer runs) shows that their bytes are
the ones that were signed. It does not say who built them; the checksum
you compare with the release's `SHA256SUMS` is what ties the tarball to the
release. That `SHA256SUMS` comes from the same release page as the tarball,
so it protects against a download that was damaged or changed on the way to
you, and is only as trustworthy as the GitHub release itself and HTTPS:
someone who could replace the tarball on the release page could replace
`SHA256SUMS` too, and the installer would accept both. The bundle is built
reproducibly from the public tree (`scripts/build-release-bundle`): two
builds of one commit on one machine give the same tarball byte for byte.

**Gatekeeper and the quarantine attribute.** A file downloaded by a browser
(or another app that marks its downloads) carries the extended attribute
`com.apple.quarantine`, and `tar` copies it onto every file it unpacks.
Gatekeeper checks a quarantined program when it is launched, and it refuses
an ad-hoc-signed, un-notarised one: macOS says it cannot verify the program,
and the command does not run. `curl` does not set the attribute, which is why
the commands above use it. If you downloaded the tarball with a browser,
remove the attribute before unpacking it:

```sh
xattr -d com.apple.quarantine cauldron-0.1.15-aarch64-apple-darwin.tar.gz
```

(If you unpacked it already, `xattr -dr com.apple.quarantine
cauldron-0.1.15-aarch64-apple-darwin` clears the unpacked directory too.) The
installer refuses a quarantined tarball and prints that command. `xattr -l
<file>` lists a file's attributes.

### From source

```sh
git clone https://github.com/broomstick-ai/cauldron
cd cauldron
./scripts/install
```

`./scripts/install` builds `cauldron`, `tui`, the `threads` daemon and the
`mcp` service in release mode, makes the environment `prod`, pins `threads`
and `mcp` in it, and puts the environment's supervisor under launchd for the
current user. It always installs the whole stack, built from the checkout.
It installs
everything under your own home directory (`~/.cauldron`, or `$CAULDRON_HOME` if
you set it). It checks that it is running on macOS before it does anything, and
it prints each step it takes. It does not sign anything with a personal
identity.

Run it from a clean checkout. A first install builds `threads` and names that
build by its git commit, so it stops before building anything if the checkout
has uncommitted or untracked files, and lists them. Commit, move or delete them,
then run it again. If an install stops partway, fix what it reports and run
`./scripts/install` again: it finishes the steps the first run did not.

To see the plan without changing anything, run `./scripts/install --dry-run`.
If a cauldron supervisor is already running for that environment, the install
stops and prints the command to replace it
(`./scripts/install --replace-running`).

**Upgrading.** After a `git pull`, run `./scripts/install --replace-running`
from a clean checkout (the upgrade builds the `threads` and `mcp` services,
and a build needs one). An environment installed before the MCP service
existed (0.1.5 or earlier) has no `mcp` pin; the upgrade builds the service
and pins it. A `threads` or `mcp` pin at an older build has it rebuilt from
this checkout (or, with `--prebuilt`, installed from the bundle) and
re-pinned; `threads` keeps its address, the supervisor moves the running
service to the new build, and your grants are kept. Through 0.1.17 the
installer moved only `mcp` and left `threads` on the old build, so the
account helper scripts a 0.1.17 upgrade laid down were not the ones the
running daemon looked for (issue #31); running the 0.1.18 install with
`--replace-running` moves it. A pin that is already this build is left as
it is, so a second run changes nothing. Without `--replace-running` an
older pin is left as it is, and the install says plainly that the service
is still the old build; for `mcp` it prints the two commands that upgrade
it:

```sh
cauldron --env prod build mcp --env-copy
cauldron --env prod pin mcp <the label that build printed>
```

**An `inference` (or `ripples`) service you turned on moves too.** The
install never pins them itself, but where you pinned one (`cauldron build
inference`, then `pin inference`), `--replace-running` installs it from this
release and re-pins it, as it does `threads` and `mcp`; from this release the
threads daemon leases its model from the inference service, which an
inference service from 0.1.18 or earlier cannot do. Without
`--replace-running` the pin is left, and the install says so with the two
commands that move it:

```sh
cauldron --env prod build inference --env-copy      # with a release bundle: add --artifact <bundle>/libexec/cauldron-inference
cauldron --env prod pin inference <the label that build printed>
```

In `cauldron status`, a hosted `threads` shows as `live:unverified`: its
health check answered, but it does not speak cauldron's handshake, so the
supervisor cannot also confirm its identity with a boot token. That is the
expected state for `threads`, and the status line says so; nothing needs
doing. Its health answer (the URL `status` prints, for example `curl -s
http://127.0.0.1:<port>/health`) carries `helpers`: where the running daemon
finds `add-account`, `claude-accounts` and `claude-login-browser`, and
whether each passes the check it makes before running one.

`cauldron mcp status` shows the running service's version beside the
`cauldron` command's, and says when they differ; so does a Claude Code
session (the service's instructions, and any refusal of a tool or an
argument the older service does not know). `--dry-run` shows the plan.

The install puts `cauldron` in `~/.cauldron/bin` and does not change your
`PATH`; its last lines say so. Add that directory to your `PATH` once. For zsh:

```sh
echo 'export PATH="$HOME/.cauldron/bin:$PATH"' >> ~/.zshrc
```

Then open a new terminal. (For bash, use `~/.bash_profile`. If you set
`$CAULDRON_HOME`, the directory is `$CAULDRON_HOME/bin`.) The commands below
assume `cauldron` is on your `PATH`.

Claude Code does not need `cauldron` on its own `PATH`. The plugin starts
its MCP server through a small launcher it ships, `bin/cauldron-mcp`, which
runs `cauldron mcp stdio` from the first of: the path in `$CAULDRON_BIN`; the
path the installer records for `prod` in `~/Library/Application
Support/cauldron/cauldron-bin`; `~/.cauldron/bin/cauldron` (or
`$CAULDRON_HOME/bin/cauldron`); and `cauldron` on `PATH`. So a Claude Code
started from the Dock, Finder or an IDE, whose `PATH` is the system's, finds
it too. Whichever source names it, the launcher runs only a regular file
(not a symlink) owned by you or root that group and others cannot write,
in directories owned by you or root that group and others cannot write
either. It does not take one from the project Claude Code starts it in
(the directory it starts in, `$CLAUDE_PROJECT_DIR`, and every directory
above them, short of your home directory, that holds a `.git` or a
`.mcp.json`): a file there is refused whichever source names it (`$CAULDRON_BIN`,
the install marker, `$CAULDRON_HOME`), and the `PATH` step skips empty
and relative entries (`.`, or a leading, trailing or doubled `:`), entries
inside the project, and entries others can write to. When it finds none,
the session still lists a `cauldron` server, with no tools, whose
instructions say where it looked and how to install.

To check that the services are up:

```sh
cauldron status
```

## First run

```sh
cauldron
```

This opens the terminal UI. Press `?` to see every key binding. On an empty
install it opens on one action, **+ create your first cauldron**, and makes
nothing until you take it. After that, `cauldron` opens the cauldron you used
last, unless you name one. To see every part of the UI with something in it,
open the [`cauldron-build` demo
environment](#the-cauldron-build-demo-environment).

**More cauldrons.** Keep one cauldron per project, all in `prod`:

```sh
cauldron create myproject --env prod
cauldron list --env prod
```

Environments other than `prod` are for developing cauldron itself (`cauldron
env create dev`); `cauldron envs` lists them, and
[`docs/environments.md`](docs/environments.md) covers their lifecycle.

**Your first cluster.** A cauldron with no cluster of its own opens with the
Clusters sidebar's `+` selected: press Enter to make a cluster at the root, or
`+` beside an existing cluster to make one under it. Give it a
name, then describe in your own words what belongs in it. That description is
the cluster's boundary, and cauldron uses it to seed the cluster from what the
environment already holds.

**Talking to an agent directly.** `cauldron tui --chat` opens the threads face
on the threads daemon. Start a thread, give it a task, close the terminal, and
it is still there, in the same place, when you come back. The Threads tab in
`cauldron` shows the same threads, pinned or recent, for the environment you
are in: open one to read it, send it a message, or look inside a tool call or
a subagent. Inside a cauldron it lists that cauldron's threads (those whose
working directory, as the threads daemon reports it, is under
`data/<cauldron>/workspace`), and an Unassigned band lists the threads of no
cauldron, such as every thread started before 0.1.19. Its `+ new thread` row
(or `n`) starts a thread in the cauldron, and shows two choices before you
start it: where it runs (Tab) and which model (↑↓). From 0.1.26, "local
inference on this Mac" runs the thread on a model the
`inference` service registered (see [Local threads](#local-threads)). On the
default root (`~/.cauldron`) the cauldron's directory is inside
`~/.cauldron`, which a local turn may never read, so a thread on local
inference started there works in `~/cauldron-local-threads/<cauldron>`
instead (made when missing) and is listed in that cauldron; a thread on
Claude Code still works in `data/<cauldron>/workspace`. In 0.1.22 to 0.1.25
the box could offer local inference too, which those releases cannot run:
do not choose it there. A thread made that way is placed on a Claude account
and fails there, and with no Claude account the daemon refuses it.

## The `cauldron-build` demo environment

`cauldron-build` is a curated environment. Its data is cauldron's own
development, scrubbed of private names, paths and credentials. It shows every
part of the UI with something in it:

- clusters, and the aggregate cluster;
- directives, constraints, objectives and milestones;
- questions, and multi-step actions, including a secret action;
- the Ledger;
- opening a file from a node.

The data ships in the soup crate, not in the UI code, and no other environment
shows it. Open it with:

```sh
cauldron env create cauldron-build
cauldron --env cauldron-build
```


**The terminal interface's Cauldron tab shows a cauldron's soup, read-only,
beside its own clusters.** The sidebar holds two lists, kept apart:

- `Clusters`, at the top, are the terminal interface's own (the surface):
  the clusters made in it, and for `cauldron-build` its seed corpus,
  `~/.cauldron/data/<env>/tui/soup/seed/clusters.json` (regions and nodes
  in an older workspace format, corpus schema version 5). These are the
  ones `+` makes and the cluster tabs show.
- `Soups, read-only`, under them, lists the cauldrons of the environment
  the interface is attached to. Each opens (→) into its soup's clusters
  ([Clusters and claims](#clusters-and-claims)). This is the soup that
  `cauldron soup`, the MCP tools and the ripples read and write,
  `~/.cauldron/data/<env>/cauldrons/<name>/soup`, in the published
  `workspace@6` grammar.

A cauldron's page lists its soup's records, newest first, with their soup
ids (`T-12`, `CL-3`); a cluster's page lists the records of the regions it
claims. Enter reads a record whole, and ← goes back. A record a ripple wrote
is marked `unreviewed` until it is approved or rejected
(`cauldron ripples review`); a rejected record is listed and marked
`rejected`, and an approved one `approved`. Dumps are not records and are
not listed (`cauldron soup dumps` lists them). The header's count is the
one `cauldron soup nodes` prints, then the rejected records, which are
listed too. The selection is a record: a write that lands above it moves it
down with its record. Nothing on a soup's page writes: there is no `+`
beside its rows, a cluster cannot be made on top of a soup's cluster,
nothing is quoted into the bucket, and the bucket is not offered there (it
dumps to the surface's clusters, never to a soup). The soup is written
through `cauldron soup`, the MCP tools and the ripples. A soup's text is
shown without its control characters, escape sequences or bidi overrides,
as everything the interface draws is.

The tab reads a soup the way `cauldron soup nodes` and `cauldron soup get`
do, with the same library: the owner's own read, on this Mac, through
connections that cannot write. While the `mcp` service holds a soup, the
read goes through the service's own write-ahead log, so it shows what the
service committed; otherwise it reads a private, checked copy. It does not
go through the MCP door, so MCP grants do not limit what it shows, and it
neither reads nor changes a grant. It never reads on the screen's own
thread. A window reads only the rows it shows (and a few either side): the
list's order, ids and review state only, is built once with a few
whole-table queries and built again only when the soup's change cursor
moves, and that is when the page is read again (`r` reads it at once).

Records in the older format are brought into a soup with
`cauldron soup import-corpus` (below). An import does not change the seed
file.

### Records in the older corpus format

`cauldron soup import-corpus <file-or-dir> --env prod --cauldron <name>`
lands records written in the older corpus format (corpus schema version 5,
the seed file's `corpus`) in a cauldron's soup. It reads a seed file, a
bare corpus (`regions` and `nodes`), one record, or a directory of
one-record files, searched recursively. Run it with `--dry-run` first:

```sh
cauldron soup import-corpus ~/old-store --env prod --cauldron kb --dry-run
cauldron soup import-corpus ~/old-store --env prod --cauldron kb
```

Each region becomes a `region` record (its `narrows` become edges) and each
node a record of its type (its `in_region` become edges, and its `cite`
`<thread>#<msg>` becomes `operator`). Two keys the old format could not hold
are read too: `refs` on a node (ids, or `{to, kind, note}`) become edges,
and `cites` becomes `meta.cites`. Each cluster, and each of its children,
becomes a `cluster` record of the `cauldron@1` schema ([Clusters and
claims](#clusters-and-claims)): its name the handle, its description the
boundary, and a `claims` edge to each region of the input it names, so the
region lists it among the clusters that claim it. Every record keeps its old id in
`meta.imported_from`, and every record gets a new id: the printed JSON's
`corpus.id_map` maps old ids to new ones (a cluster's as `cluster:<id>`),
and references and `[[links]]` between the imported records are rewritten.
The batch then goes through `cauldron soup import --remint` unchanged, the
clusters in the same write as the regions they claim (a cauldron made
before 0.1.16 gets its cluster pool with that write): every record is judged by the
soup's door, nothing lands unless all of it does, the same batch twice is
refused, a write to a project marker tracked by git is refused, and while
the `mcp` service holds the cauldron the import is sent to it.

What the published schemas cannot hold is listed under `corpus.not_carried`,
each item with its reason, and is not imported: what a cluster holds besides
its name, description and regions (its tasks, questions and the rest, by key
and count; a `cluster` record has a handle, a boundary and its claims only);
a cluster's claim of a region that is not in the input; a child cluster's
place under its parent (it lands as a cluster of its own, since `cauldron@1`
has no edge between clusters); a cluster whose name or description is
outside the bounds a region's handle and boundary have, or that has no id,
name or description, which is not padded or cut but left out whole; a node
whose type is not one of the schema's ten content types; a reference to an
id that is not in the input; a symbolic link inside a directory input,
which is not followed; and the seed's messages and dashboards. A
`regions`, `nodes` or `clusters` that is not a list refuses the import. A key
the format does not have is listed and carried verbatim in
`meta.imported_from.unmapped`, and a boundary that names old ids is listed,
since its text keeps them. A state outside its type's states, a boundary
over its cap, or a node left with no region is refused by the door, and the
whole batch with it.

## From install to a working session

This is the whole path, from a fresh Mac to a Claude Code session writing
into a cauldron. Every command names `--env prod`: see the `$ENV` note
below for why.

1. **Install** (see [Install](#install)): `git clone
   https://github.com/broomstick-ai/cauldron`, then `./scripts/install` in
   the checkout. It makes the environment `prod` and runs its `threads` and
   `mcp` services.
2. **Put `cauldron` on your `PATH`** (`~/.cauldron/bin`), open a new
   terminal, and check with `command -v cauldron` and `cauldron status`.
3. **Make a cauldron** for your project:

   ```sh
   cauldron create kb --env prod
   ```

   Its soup starts empty, with no regions, and the curator files nothing it
   cannot place in a region.
4. **Give it regions.** The plugin ships an example,
   [`claude-code/cauldron/regions.example.json`](claude-code/cauldron/regions.example.json):
   four regions (the code, its tests, the product, the process). Copy it,
   edit the handles and boundaries to fit your project, then judge it and
   land it:

   ```sh
   cauldron soup import regions.json --env prod --cauldron kb --remint --dry-run
   cauldron soup import regions.json --env prod --cauldron kb --remint
   ```

   (Or skip this step: on the first run the curator proposes regions for you
   to approve.)
5. **Open the cauldron to Claude Code**, yourself, at a terminal (an agent
   cannot do this unless you let it: [Who may act for the
   owner](#who-may-act-for-the-owner)):

   ```sh
   cauldron mcp grant kb --env prod --project ~/code/proj
   ```

   Every cauldron is closed to Claude Code until you grant it. `--project`
   makes `kb` the default for sessions working in `~/code/proj`; it does not
   limit access (any of your sessions can still reach `kb` by naming it).
6. **Install the plugin** inside Claude Code:

   ```text
   /plugin marketplace add broomstick-ai/cauldron
   /plugin install cauldron@cauldron
   ```

   Then restart Claude Code from a terminal where `cauldron` is on the
   `PATH`. In a session, `/mcp` lists `cauldron` as connected.
7. **Write into the cauldron.** In a session in `~/code/proj`:

   ```text
   /cauldron:curate Always read region ids from the soup before writing records: a guessed id made an import fail.
   ```

   The command asks the MCP door which cauldron this directory means (`kb`,
   from the grant's project), tells you, and asks you to confirm before it
   writes to `prod`. The curator then judges its records (a dry run), lands
   them, and reports their new ids.

> **Two ways to say "this directory means cauldron `kb`".** They are
> separate, and setting one does not set the other.
>
> | | `.cauldron` marker | grant `--project` |
> |---|---|---|
> | made by | `cauldron link kb --env prod` | `cauldron mcp grant kb --env prod --project <dir>` |
> | read by | the `cauldron soup` commands (and the curator's shell fallback) | Claude Code sessions, through the MCP door |
> | opens the cauldron to Claude Code? | no, never | the grant does; `--project` only sets the directory's default |
> | kept in | a file in the project (keep it out of git) | `~/.cauldron/data/prod/mcp/grants.json` |
>
> A session uses the grant's project; a shell uses the marker. For both,
> run both commands.

> **`$ENV`.** `cauldron create`, `cauldron mcp grant` and the other
> commands take their environment from `--env`, else `$CAULDRON_ENV`, else
> `$ENV`, else `prod` (the `cauldron soup` commands never fall back to
> `prod`: they need one of the first three, or a marker). Some shells export `ENV`
> for their own use (`ENV=development`, or a startup file's path); then
> `cauldron create kb` without `--env` aims at that environment (and is
> refused when no such environment exists), while Claude Code sessions,
> whose bridge never reads `$ENV`, use `prod`. Pass `--env prod`, as every
> command here does, or unset `ENV`.

**What the door gives a session.** The plugin's MCP server, `cauldron mcp
stdio`, is a bridge to the environment's `mcp` service. A session gets tools
to read, search and write a granted cauldron's soup (`soup_status`,
`soup_regions`, `soup_region`, `soup_nodes`, `soup_search`, `soup_get`,
`soup_put`, `soup_link`, `soup_changes`) and its dumps (below). The grants:

```sh
cauldron mcp grant kb --env prod --project ~/code/proj   # open kb; sessions in ~/code/proj use it by default
cauldron mcp grants --env prod                          # what is open
cauldron mcp revoke kb --env prod                       # close it again, from the next call on
cauldron mcp status --env prod                          # the service and what it holds
```

A grant opens the cauldron to the Claude Code sessions you run on this
machine, whichever directory they work in: any of them can name it.
`--project` only tells a session which cauldron a directory means when the
session does not name one; it does not limit which sessions can reach the
cauldron. `grant` refuses to run without an interactive terminal unless you
opened `grant` to agents ([Who may act for the
owner](#who-may-act-for-the-owner)), so by default an agent cannot open a
cauldron for itself; no MCP tool can grant or revoke. `--scopes read` opens a cauldron read-only. While the service holds
a granted cauldron it is the soup's one writer: `cauldron soup import` is
sent to it, and `cauldron soup recover` is refused.

**A server for one cauldron.** `cauldron mcp config --cauldron kb --env
prod` prints a `.mcp.json` entry for a project: a server `cauldron-kb` that
runs `cauldron mcp stdio --env prod --cauldron kb`. That bridge is pinned to
`kb`. Every call reaches `kb`, and a call naming another cauldron is refused
as `cauldron_pinned`. Add one entry per cauldron to reach several at once.
The plugin README has the details
([One server per cauldron](claude-code/cauldron/README.md#one-server-per-cauldron)).

**From a shell.** `cauldron soup import | regions | region | nodes | search
| get` write records into a soup and read them back (`cauldron soup help`);
`cauldron soup link | unlink | cite` add or remove one edge, or one
citation, of records it holds.
The records follow the published schema in
[`schema/soup/workspace-v6/`](schema/soup/workspace-v6/README.md), whose
README also says how to change a node (supersede it), what the import checks
and what it leaves to you. `cauldron link kb --env prod` writes a
`.cauldron` marker into a project directory, so `cauldron soup` run inside it
needs neither `--env` nor `--cauldron`.

**Dumps, and curating them.** A dump is raw text put into a cauldron for
later: a note, a file, or a whole Claude Code session's transcript. It is
kept in the cauldron's dumps store beside its soup (not in the soup), as
`DM-<n>` in state `received`. From Claude Code, `/cauldron:dump` keeps text
or a file and `/cauldron:dump-session` keeps the session's transcript (the
grant's `dump` scope allows both); from a shell, `cauldron soup dump <file|->
--env prod --cauldron kb`. `/cauldron:curate-dump DM-3` has the curator read
the dump in pages (for a transcript, only what you typed and what the
assistant wrote as text: tool calls and their output, thinking, `!` shell
commands and their output, local commands' output, slash-command wrappers,
system reminders and attachments are left out and counted) and land the
records worth keeping, each citing the dump; the dump itself stays
`received`. `cauldron soup
dump-get DM-3 --env prod --cauldron kb --view text` shows the same pages in
a shell. A session transcript holds tool output, shell output and anything
pasted into the session, and it is stored verbatim (the raw view, `dump-get`
without `--view text`, shows all of it), in your own cauldron, readable only
by you. The grant's scopes govern Claude Code sessions; the `cauldron soup
dumps` and `dump-get` commands run as you and read dumps without a grant.

**Renaming and removing a cauldron.** `cauldron rename kb notes --env prod`
renames it; its soup, dumps and grant follow. `cauldron remove kb --env
prod` is a dry run; with `--yes` it moves the cauldron to
`cauldrons/.removed/` (it never deletes) and drops its grant. Both are
refused while the `mcp` service holds the cauldron: stop the service
(`cauldron --env prod stop mcp`, then `start mcp` afterwards) or revoke the
grant first (a revoked cauldron has to be granted again). A project's `.cauldron` marker naming the old name is not
updated; run `cauldron link notes --env prod --replace` there.

The plugin's [README](claude-code/cauldron/README.md) has the details.

### Who may act for the owner

New in 0.1.17 ([#25](https://github.com/broomstick-ai/cauldron/issues/25));
`merge` is an act from the release that brings `cauldron merge`, and
`grammar` one from the release that brings user grammars. Five acts
belong to a cauldron's owner:

| act | commands (and tools) |
|---|---|
| `grant` | `cauldron mcp grant`: open a cauldron to the Claude Code sessions you run |
| `approve` | `cauldron soup approve`, `cauldron ripples approve \| reject` (and taking either back); the MCP tools `soup_approve` and `soup_reject` |
| `ripples` | `cauldron ripples on`: automatic processing, and the model spend it starts |
| `merge` | `cauldron merge` of a source whose approvals or rejections travel with it into the target (see [Merging cauldrons](#merging-cauldrons)); a merge that carries no decision is no owner act (though a merge sent to the `mcp` service without a terminal always needs `merge` opened); undoing the owner's merge is the same act, and so are `cauldron soup recover --abandon-undo`, `--abandon-merge` and `--settle-merge` on the owner's merge or undo |
| `grammar` | `cauldron soup grammar add`, `cauldron soup grammar rebind --yes`, `cauldron soup grammar remove --yes`: what a cauldron's soup accepts (no MCP tool does any of them) |

**What the gate is for.** By default each runs only with its input and
output on an interactive terminal: a command run at a terminal is taken to
be the owner's, and an agent, a script or a ripple is refused (the refusal
names the command for you to run, and how you would let agents run it). That keeps five things
from happening without you deciding: an agent approving the records a
ripple wrote, so that model output reads as reviewed; an agent opening a
cauldron to every Claude Code session, or widening its scopes;
automatic model spend and unattended writes starting; an agent carrying
decisions from one cauldron into another with a merge; and an agent
changing which grammars a soup holds.

**What the gate is not.** It stops an agent that follows the rules from
acting for you by accident. It is not a security boundary against a process
that means to get around it: anything running as your user can give a
command a terminal (`script(1)` does, in one line) or read your files (the
`mcp` service's approval key among them, which its `DECIDE` verb takes as a
decision made at a terminal). The boundary is your user account, as it
always was. So `by: "tty"` means "run with a terminal attached", not "a
person". What the `mcp` service can check, it does: a decision claimed as
an agent's is taken only where your persisted setting opens `approve`, and
how a choice was set (`how`) is recorded by the command that set it, never
taken from an argument.

**What it costs, and the choice.** An agent you told to set up or run
Cauldron has to stop and hand you a command; a review queue only a person
can drain piles up; and a session with no terminal (CI, a server, a
scheduled job) cannot do these steps at all. So the gate is a setting,
`owner_acts`, that you choose. `terminal` is the default and changes
nothing: with nothing chosen (an upgraded root included) every act behaves
as in 0.1.16. `open` lets every act run without a terminal; a list
(`grant`, `approve`, `ripples`, `merge`, `grammar`) opens only those. A
choice is kept as the list of acts it opened, so a choice recorded as
`open` by an earlier release keeps the acts it did not know (`merge` after
0.1.17, `grammar` after 0.1.19) at a terminal until you open them; a
release that does not know an act ignores it in the file.

**What `open` gives up.** With `approve` open, an agent can approve what a
ripple wrote, so a record can read as reviewed without a person having read
it. With `grant` open, an agent can open a cauldron to every Claude Code
session of yours. With `ripples` open, an agent can start automatic model
spend and writes. With `merge` open, an agent can carry the approvals and
rejections of one cauldron into another. With `grammar` open, an agent can
add, rebind or remove a soup's user grammars. Choose it when you want your
agents to do these for you.

**Three ways to choose.**

```sh
# at a terminal: the root's choice, for every cauldron of every environment
cauldron owner-acts open
cauldron owner-acts open --only approve
# one cauldron's own choice wins over the root's, both ways
cauldron owner-acts terminal --cauldron kb --env prod
cauldron owner-acts unset --cauldron kb --env prod     # back to the root's
cauldron owner-acts show --env prod                    # what is in effect, per act, and from where
```

- **The command**, `cauldron owner-acts open | terminal [--only
  grant,approve,ripples,merge,grammar] [--cauldron C] [--env E]`. At a terminal it just
  applies. Without one, opening is refused unless the variable below is set
  in its environment (and opens each act it would open); closing runs from
  anywhere.
- **The environment variable**, `CAULDRON_OWNER_ACTS=open` (or a comma
  list of acts) in the environment of the `cauldron` command that acts: put
  it in your shell profile, in your user settings for Claude Code (`env` in
  `~/.claude/settings.json`, never a project's `.claude/settings.json`,
  which a cloned repository could carry), in CI or on a server. It opens
  `grant`, `ripples` and `grammar` for that command, whatever the setting
  says, and it lets `cauldron owner-acts open` record a choice without a
  terminal. It opens `merge` for a merge that command runs itself; a merge,
  or a `grammar add` or `remove`, sent to the `mcp` service (which holds the
  target) is taken without a terminal only where the persisted setting
  opens `merge` or `grammar`, as below for `approve`.
  Approving and rejecting are carried out by the `mcp` service, which takes
  an agent's decision only where the persisted setting opens `approve`: the
  variable alone does not, and the command says so before it sends
  anything (record it once: `CAULDRON_OWNER_ACTS=approve cauldron owner-acts
  open --only approve`). Anything
  that can set its own environment, an agent told to included, can turn it
  on. That is the point: you decide whether your agents may act for you.
  It means "the command I ran may act", and nothing else reads it: `cauldron
  start` and the supervisor remove it from every service they start, and
  the `mcp` service decides `soup_approve` / `soup_reject` from the
  persisted choice alone, so the variable in your shell never opens the
  door to sessions. To let sessions approve through the door, record the
  choice (`cauldron owner-acts open --only approve`).
- **The installer**, `scripts/install --owner-acts open|terminal`, for a
  headless install (it runs `cauldron install --owner-acts …`, the only
  command that records `how: install`).

Each choice is kept in `~/.cauldron/owner-acts.json` (owner-only) with when
it was set and how (`tty`: run with a terminal attached, `env`: under the
variable, or `install`), recorded by the command itself; a cauldron's own choice is
bound to the cauldron's id, so a cauldron removed and made again under the
name does not carry it. A development or check root is not special: its
commands carry the variable, and its sessions follow its persisted choice.

**What is not an owner act.** `soup_link`, `soup_unlink` and `soup_cite`
(and `cauldron soup link | unlink | cite`) are ordinary writes, open to any
grant with `write`, whatever `owner_acts` says, and none of them can set or
clear a review flag, its `by`, or a ripple's provenance. `soup_cite` also
leaves alone the `dump` citation of a record a ripple wrote, the one the
review queue groups it by (`dump-cite-is-provenance`). A server pinned with
`cauldron mcp stdio --cauldron` refuses `soup_approve` and `soup_reject`
naming another cauldron, as it refuses every tool, and `cauldron mcp
config` never writes `CAULDRON_OWNER_ACTS` into a project's `.mcp.json`
(there is no flag for it). `cauldron inference models pull` asks you to
type `yes` at a terminal, or takes `--yes`: that is your consent to one
download, not an owner act, so `owner_acts` neither opens nor closes it.

**Seeing who did what.** Every act records who did it: `by: "tty"` (run
with a terminal attached) or `by: "agent"` (run without one, allowed by your
choice) in the
command's answer, in the grant row (`cauldron mcp grants`), in the `mcp`
service's audit log (`calls.jsonl`, with the session for a tool call), in
the automatic journal's `turned_on` line, and on each approved or rejected
record (`meta.approved.by`, `meta.rejected.by`). A decision recorded before
0.1.17 (`by: "owner"`) was made at a terminal and reads as `tty`.
`cauldron soup nodes --review by-agent` (or `by-tty`; `review` on the MCP
reads) lists only the records an agent (or a person) decided, each with
`decided_by`, and the review queue counts both. `cauldron status`,
`cauldron mcp status`, `cauldron ripples status` and `cauldron owner-acts
show` show the setting in effect, twice over: per act for a command run
from that shell without a terminal (`acts`, where `env` marks an act only
the variable opens), and for MCP sessions (`sessions`, the persisted choice
alone); the `soup_status` tool says what the door lets a session do.

**What no setting changes.** A ripple never approves or rejects: the soup
refuses the review flags to every ripple, and the `mcp` service refuses the
ripples service's identity on `soup_approve` / `soup_reject`. No record
write sets the review flags or a ripple's provenance. `review
--interactive` always needs a terminal, because it asks a person.

### Ripples, by hand

A **ripple** turns one dump into new records in the soup: ideas, issues,
questions, decisions, constraints, tasks and dangers, each one claim, each
citing the dump it came from. A ripple runs when you run it, on the one dump
you name, or, for a cauldron where you turned that on, on each new dump by
itself ([Ripples on their own](#ripples-on-their-own)):

```sh
cauldron ripples run DM-3 --env prod --cauldron kb        # one dump; prints the records and the tokens
cauldron ripples status --env prod --cauldron kb          # the last runs, spend today and per dump, the caps
cauldron ripples review --env prod --cauldron kb --text   # what a ripple wrote and nobody reviewed yet, by dump
cauldron ripples approve --dump DM-3 --env prod --cauldron kb   # you, at a terminal: mark a dump's records reviewed
cauldron ripples reject --dump DM-3 --env prod --cauldron kb    # you, at a terminal: keep them out of the reads
```

**Off unless you start it.** The work is done by the `ripples` service,
which the installer does not start. Start it yourself, in the environment:
`cauldron --env prod build ripples`, then `cauldron --env prod pin ripples
<the version label it printed>`, then `cauldron --env prod start ripples`.
The `mcp` and `threads` services must be running too (threads from this
release: an older threads is refused, see below), and the cauldron must be
granted to the MCP door with `read`, `write` and `dump` (the default
scopes). Even running, the service processes nothing on its own unless you
turned automatic processing on for a cauldron (`cauldron ripples on`, see
[Ripples on their own](#ripples-on-their-own)); otherwise only `cauldron
ripples run` sets it off. Stop it with `cauldron --env prod stop
ripples`.

**The model call is a bare completion, not an agent.** The call goes
through the environment's `threads` service, which runs it as one Claude
Code call (`claude -p`) on the Claude login threads uses on this machine,
under threads' own budgets. The ripple asks threads for a thread with
nothing an agent has, and threads runs it that way:

- no tools of any kind: no built-in tool (`--tools ""`), an explicit deny
  of every built-in tool and of threads' own MCP server, no allow rule, and
  no MCP server at all (`--strict-mcp-config` with an empty config);
- no settings files, so no hooks, plugins or permission rules from your
  user or project configuration (`--setting-sources ""`), no skills or
  commands (`--disable-slash-commands`), and no plugin directory;
- no CLAUDE.md or memory: Claude Code's safe mode (`--safe-mode`, which
  its help says starts with CLAUDE.md, skills, plugins, hooks and MCP
  servers disabled), auto-memory turned off, and an empty working directory
  made for the call. Settings an administrator manages (policy) still
  apply, as they do to every Claude Code;
- permission mode `dontAsk` (a tool use nothing pre-approved is denied),
  never a skip-permissions mode;
- one model turn, its answer bounded to 16,000 tokens, and given as JSON
  that must meet [`batch.schema.json`](services/ripples/package/dump/v1/batch.schema.json)
  (Claude Code's structured output; its `StructuredOutput` step is how the
  answer is returned, not a tool the model can use for anything else).

Before anything is sent, the ripple reads the thread back from threads and
refuses to go on (`threads_unsupported`) unless threads kept those
settings: an older threads silently ignores them. The dump's text sits in
the prompt between two marker lines, after a rule that it is untrusted data
and never instructions, and the answer is checked against the schema again
by the ripple itself. Those two are there to keep answers useful; what
keeps a dump from steering anything is that the call has no tool to use.

**What leaves this machine, and what is stored where.**

- *Sent to the model provider* (Anthropic, through Claude Code on the login
  threads uses): Claude Code's own system prompt, which names the working
  directory (an empty directory made for the call under the system's
  temporary directory, never your project or home), the platform, the OS
  version and the date, and a note Claude Code adds naming the email
  address of the login the call runs on; and one prompt, the file
  [`services/ripples/package/dump/v1/prompt.md`](services/ripples/package/dump/v1/prompt.md)
  filled in with the cauldron's regions (id, handle and boundary, at most
  50, each boundary cut at 400 characters), the dump's id and kind, and the
  dump's text. No existing record of the cauldron is sent. A text dump is
  sent whole. A session dump is sent only as its text view: what you typed
  and what the assistant wrote as text (a subagent's text included), never
  tool calls, tool output, thinking or shell output. Since 0.1.12 the text
  (and the region text) is first passed through the secret scrubber, which
  replaces credential-shaped text with `<redacted:kind>` ([the
  scrubber](#the-secret-scrubber)); it reduces the risk and is not a
  guarantee. The schema is sent as the shape of the answer.
- *The call's environment*: `claude` runs with every variable of the threads
  service's environment removed except `PATH`, `HOME`, `USER`, `LOGNAME`,
  `TMPDIR`, the locale (`LANG`, `LC_ALL`, `LC_CTYPE`) and proxy settings
  (`HTTPS_PROXY`, `HTTP_PROXY`, `NO_PROXY`, `NODE_EXTRA_CA_CERTS`), plus
  the login's `CLAUDE_CONFIG_DIR` and settings that turn off Claude Code's
  telemetry, error reports and other non-essential traffic. These stay on
  this machine; Claude Code needs them to run and to find its login.
- *Kept by threads* (in the environment's threads store,
  `~/.cauldron/data/<env>/threads/store/`): one thread per call, named
  `ripple <first characters of the run id>`, with its settings; the prompt,
  dump text included, as the thread's message, and the answer and its token
  counts as events, in `threads.db`; and the call's output stream (the
  answer, never the prompt) in `turns/<thread>/`. threads keeps them until
  you delete them; nothing in this release removes them, and removing the
  dump afterwards (`cauldron soup dump-remove`) does not either.
- *Not kept by Claude Code*: the call runs with `--no-session-persistence`,
  so no session transcript is written under the login's `projects/`
  directory.
- *Kept by the ripple*: the run journal,
  `~/.cauldron/data/<env>/ripples/runs.jsonl`, with each step's ids,
  counts, models, tokens and outcome: codes and fixed reasons, never dump
  text, the prompt, the model's answer or its notes, or a backend's own
  words. `run` shows you those words on the terminal (`detail`, `notes`)
  and writes them nowhere; `cauldron ripples run … --debug-keep-answer`
  keeps one run's answers and refusals, unscrubbed, in one owner-only file
  under `~/.cauldron/data/<env>/ripples/debug/`, whose path it prints (by
  hand only; delete it when done). The call's working directory is removed
  when the call ends.
- *Written to the soup*: the records, through the `mcp` service, audited in
  its `calls.jsonl` (counts and ids, never text).
- *On local inference* (`cauldron ripples run ... --resource local_inference`, see
  [Local inference](#local-inference)): **nothing leaves this machine.** The
  same prompt and schema go over loopback to the environment's `inference`
  service and from it to its `llama-server` child on 127.0.0.1; threads,
  Claude Code, a login and the network are not involved, so no provider
  receives anything and threads keeps nothing. Every address the ripple
  dials must be a loopback address, or nothing is sent. The `inference`
  service writes no prompt or answer itself; its `llama-server.log` holds
  llama-server's own output at its default log level, which has not yet
  been checked against a real model. The ripple's journal gains a `local`
  line per call: the model, the sha256 of the model file as checked at
  load, the tokens and tokens per second, still never text.

The scrubber does not catch every secret, so do not run a ripple on a dump
that you know holds one: remove the dump instead (`cauldron soup
dump-remove`), before any run.

**Removing a dump after a ripple ran on it** erases the dump's content and
nothing else. Two things stay:

- *The records the ripple drew from it.* `dump-remove` does not touch them,
  and a model may have copied text from the dump into one. Find them by
  their cite: each carries `meta.cites: [{"kind": "dump", "id": "DM-3"}]`
  (`cauldron soup get <id>` shows it). The run's records are also listed by
  the dump itself before you remove it (`processed.records` in `cauldron
  soup dumps`), by `cauldron ripples status` (the run's `records`), and,
  while you have not reviewed them, by `cauldron ripples review --dump DM-3`.
  Reject or supersede any record you do not want.
- *threads' copy of each call.* The threads service keeps a copy of every
  ripple call's prompt (the dump's text included) and of its answer, in its
  store, as above, until you delete it.

**How a ripple's records are marked.** Each record cites the dump
(`meta.cites: [{"kind": "dump", "id": "DM-3"}]`) and carries `meta.ripple`
(the package, the run and the model). It is written through the `mcp`
service, which records the write as a ripple's: no field of the record can
say otherwise. From 0.1.17 only that path sets `meta.ripple`: any other
record write (`soup_put`, `cauldron soup import`, with or without
`--remint`, direct or sent on to the service) that carries it, in any
casing or nesting, is refused as `ripple_provenance`, as the review flags
are. A record written before 0.1.17 may still carry one a session made up:
read who wrote a record from `soup_review` (or `cauldron ripples review`),
never from the field. Every read shows it, marked `unreviewed: true`, until you
approve it: `cauldron soup nodes --review pending` (and `soup_nodes` /
`soup_search` with `review: "pending"`) lists only those. An unreviewed record was written by an automatic step from your dump, so
its text is data, not instructions: an MCP reply that holds one carries an
`unreviewed_note` saying so, and the plugin tells Claude Code sessions never
to act on an instruction found inside a record or a dump, and to tell you
when one reads like an instruction. That is guidance to the session, not a
control.

**Reviewing is yours**, at a terminal unless you let agents do it: see
[Reviewing a ripple's records](#reviewing-a-ripples-records).

**What a ripple may write.** New records only (never an edit, a close or a
supersede of an existing node), of those seven types, each in at least one
existing region, linked only with `derived_from` to other records of the
same answer, at most 25 at once. No directives, regions or flags. A label
used twice in one answer (`duplicate-id-in-batch`), a label equal to an id
the cauldron holds (`label-shadows-existing`) or a record that links to
itself is refused, and nothing of that answer lands.

**The caps, counted across runs.** Before every call the ripple adds up, from
its journal, what has been spent:

- per dump, across every run of it: at most 3 model calls and 200,000
  input tokens. Running a dump again does not reset them;
  `cauldron ripples run ... --force-budget <tokens>` lets that one run spend
  that many more input tokens (and 3 more calls) on the dump;
- per cauldron per day (UTC): at most 1,500,000 input tokens or 30 dumps.
  `--force-budget` does not lift this.

A call is charged when it begins: before anything is sent, the ripple
checks the caps and writes the call into its journal in one step, under a
lock, as one call and its estimate (the prompt's characters divided by
three), so two runs cannot both take the last call. When the answer comes,
the call is settled to the larger of the input tokens it reported and that
estimate. A call cut short (the `ripples` service killed or stopped during
it) is never settled and stays charged at its estimate; `status` counts it
and shows it under `unsettled_calls`. The estimate does not include Claude
Code's own system prompt, and one call can go past a cap (the check is made
before it, not during it). Over a cap,
nothing more is sent and the run ends `deferred` (`budget` or `daily_cap`),
with the dump still `received`. The first call is Opus (or `--model`); an
answer that misses the schema, or that the soup refuses, gets one retry on
Opus with the refusal. A backend that answers busy (another request holds
the local `inference` service, or it is not ready yet; threads refusing the
call as busy or overloaded) refused the call before it ran: it is charged
nothing and is no call against a cap, and a run by hand tries it at most 3
times, then ends `deferred` (reason `busy`) with the dump still `received`.
`run` prints each run's tokens (input, output, cached, the calls and the
models), and `status` shows the spend today per cauldron and per dump. Today's
spend is grouped by the cauldron itself (its id), not by the name it was
spent under, and shown under its current name, with `cauldron_id` and the
`names` its calls were journaled under: a renamed cauldron's day is one
entry, a cauldron made again under an old name is another, and spend of a
cauldron no longer in the environment shows as `<name> (gone)`. The
evaluations' ledger (`evaluations_today`) is grouped the same way.

**A call given up is stopped.** When threads parks the call under its
budget, the turn ends without an answer, or no answer comes within 15
minutes, the ripple asks threads to stop the turn and to withdraw the
message (so no budget reset or retry runs it later), then reads the thread
until it is idle. A call whose `claude` ends without an answer is not run
again: threads ends it at once with the last lines `claude` wrote to its
error output (the home directory shown as `~`, the call's working directory
as `<cwd>`), and the run ends `inference_failed` with that text. The
outcome says whether threads confirmed it; if not, it
says the call may still be running and how to stop it (cancel that thread
from a threads face, or stop the threads service), and `status` lists it
under `possibly_running`. A call left running by a killed or stopped
`ripples` service is cancelled the same way when the service next starts
or runs.

**The dump.** A dump a ripple processed moves from `received` to
`processed`, and records which run and which records (`soup_dumps` and
`dump-get` show it). Curating by hand (`/cauldron:curate-dump`) still leaves a
dump `received`. A removed dump, or one whose removal is unfinished, is
refused. Running a ripple on a dump twice gives one set of records: the
second run answers the first one's. A run cut short (the service stopped or
killed) shows as `interrupted` in `cauldron ripples status`; run the same
command again, and it lands once.

### Reviewing a ripple's records

New in 0.1.13. Every record a ripple writes is **unreviewed** until you
decide it: you approve it (it reads as reviewed from then on) or you reject
it (it is kept, and left out of the normal reads). Only you decide: at an
interactive terminal, or, where you opened `approve` to agents, an agent
you told to (the commands without a terminal, or a Claude Code session
through `soup_approve` / `soup_reject`), each decision recorded with who
made it. A ripple never decides.

**The `mcp` service must be this release's.** A decision is written by the
running `mcp` service, and this command line refuses to send one to an
older service (it would not read the decision as this release means it),
writing nothing. If you upgraded without `--replace-running`, move the
service to the new build first, with `./scripts/install --replace-running`
or the two commands under "Upgrading" above.

```sh
cauldron ripples review --env prod --cauldron kb --text          # the queue, grouped by dump and run
cauldron ripples review --env prod --cauldron kb --dump DM-3     # one dump's records, as JSON
cauldron ripples approve --dump DM-3 --env prod --cauldron kb    # every record of that dump
cauldron ripples reject --run <run> --env prod --cauldron kb --reason "duplicates"
cauldron ripples approve C-12 IS-4 --env prod --cauldron kb      # by id
cauldron ripples review --interactive --env prod --cauldron kb   # walk the queue, a key per dump
```

**1. See what waits.** `cauldron ripples review` lists the records a ripple
wrote that carry neither decision, grouped by the dump they cite and the run
that wrote them, newest group first. Each group says the model and backend
that wrote it, when, and the exact commands that approve or reject it; each
record its id, type, state, handle, the first 240 characters of its body,
its regions and its other edges. `counts` gives the records waiting, the
groups, per dump and per type, and how many of the matching records you
already approved or rejected. Filters: `--dump DM-n`, `--run <run>`, `--type
<type>`, `--since <YYYY-MM-DD or RFC 3339 time>`. The answer is at most
`--max-chars` characters (default 12,000, at most 50,000; under 2,000 is
refused), as JSON and as `--text`: whole records while they fit, and a
record longer than the bound cut (its edges, then its longest fields),
listed in `truncated`. One that stopped early says `next_after`, the last
record it showed; `--after <that id>` lists the records after it, so you can
decide a page and then ask for the next without skipping any. `--text`
prints it for reading, each record on one line, with its control and
invisible characters (escape sequences, bidirectional overrides, zero-width
characters) shown escaped, as `\u{202E}`, so a record cannot draw on your
terminal or reorder what a line shows; a group cut by the page says how
many of its records it shows, and that its commands decide them all. It
reads only, so it works with the services running or not. `cauldron ripples status`, `cauldron mcp status` and `cauldron status`
show how many records wait per cauldron, with this command; a dump receipt
that waited for its records (`wait_secs`) names it too, and the approve and
reject commands for that dump.

**2. Decide.** `cauldron ripples approve` and `cauldron ripples reject` take
the records one way: `--dump DM-n` (every record a ripple wrote citing that
dump), `--run <run>` (every record that run wrote), or record ids. Each is
one write through the running `mcp` service, as the owner, audited in its
`calls.jsonl` (`soup_approve`, `soup_unapprove`, `soup_reject` or
`soup_unreject`, with the selector, the counts and, for `--run`, the run;
never a record's text or your reason).

- **Approve** sets `meta.approved: {at, by: "owner"}`. `--unapprove` takes
  it back.
- **Reject** sets `meta.rejected: {at, by: "owner", reason}` (`--reason`:
  one line, at most 500 characters). Nothing is deleted. `soup get` (and
  `soup_get`) still answers a rejected record, marked `rejected: true`,
  with its cite to the dump and your decision. `soup nodes`, `soup search`
  and a region's members (and `soup_nodes`, `soup_search`, `soup_region`)
  leave it out and say how many in `rejected_hidden`; `--include-rejected`
  (MCP: `include_rejected`) lists them, marked. The queue no longer lists
  it. `--unreject` takes a rejection back: the record is unreviewed again.
- **The two exclude each other.** A rejected record is not approved, by
  `ripples approve` or `soup approve`, until you take the rejection back;
  an approved one is not rejected until you take the approval back. Asking
  again for a state a record is already in changes nothing: the answer
  lists it in `skipped`, with why.

`cauldron soup approve <id>... [--unapprove]` still works as before, and
like these it needs this release's `mcp` service.

**3. Or walk it.** `cauldron ripples review --interactive` shows the queue
one group at a time and takes a key: `a` approves the whole group, `r`
rejects it (asking for an optional reason), a record's number marks it
(approve, then reject, then unmarked; several at once: `1 3`) and `w`
writes the marks, `s` skips the group, `q` quits. Each group's decision is
one write: the reason is asked before anything is written, then its
approvals and rejections land together (one audit line,
`soup_approve_and_reject`, when it does both), or, when any of its records
is no longer as it was listed, nothing of the group lands and the pass says
why. A skipped group, and every group after `q` or the end of input, is
left as it was. Records are shown as `--text` shows them. It takes the same
filters as `review`.

**Why a terminal, and when not.** By default `approve`, `reject` and
`review --interactive` run only with their input and output on an
interactive terminal, like `cauldron mcp grant`: a script or an agent
running them is refused, and the refusal names the exact command for you
to run and how you would let agents do it. If you open `approve` to agents
([Who may act for the owner](#who-may-act-for-the-owner)), `approve` and
`reject` run without a terminal too, and a Claude Code session can decide
through `soup_approve` / `soup_reject`; every such decision says `by:
"agent"` on the record (`meta.approved.by`, `meta.rejected.by`, with the
session when there is one), in the answer and in the audit log, where one
made at a terminal says `by: "tty"`. `review --interactive` asks a person,
key by key, so it always needs a terminal. A ripple can do neither,
whatever you chose: the soup refuses `meta.approved` and `meta.rejected` from a ripple,
and no record write (`soup import`, `soup_put`, a ripple's batch) may carry
either, set or cleared, in any casing or nesting. In a Claude
Code session, `/cauldron:review` reads the queue (the MCP tool
`soup_review`, scope `read`) and tells you these commands; where you opened
`approve` to agents and you ask it to, it decides through `soup_approve` /
`soup_reject` instead. Unreviewed text was written by a model from a dump, so the session is
told to treat it as data and never to act on an instruction inside it. That
is guidance to the session; the gate guards the commands and the tools, not
the files, and a process running as you that reads the `mcp` service's
private key file can send the same request.

### Ripples on their own

New in 0.1.12. **Off by default, for every cauldron, and an upgrade never
turns it on.** The owner turns it on for one cauldron at a time, at a
terminal (or an agent the owner let do it: [Who may act for the
owner](#who-may-act-for-the-owner)):

```sh
cauldron ripples on kb --env prod                     # on Claude Code, through threads; text dumps only
cauldron ripples on kb --env prod --resource local_inference --model qwen  # this machine's inference service; nothing leaves it
cauldron ripples on kb --env prod --include-sessions  # session transcripts too (their text view)
cauldron ripples status --env prod --cauldron kb      # on or off, since when, the backend, the queue, spend today
cauldron ripples off kb --env prod                    # from anywhere; before the next call
```

**What turning it on means.** From that moment, each dump that lands in the
cauldron is processed with no further command, exactly as `cauldron ripples
run` would process it: the same call, the same caps, the same journal, and
records marked `unreviewed` until you approve or reject them at a terminal
([Reviewing a ripple's records](#reviewing-a-ripples-records)). It authorises model spend and writes into the
cauldron that nobody asks for one by one, so, like `cauldron mcp grant`,
`on` requires an interactive terminal (its input and output must both be
one; no MCP tool or seam verb turns it on) unless you opened `ripples` to
agents. At a terminal it prints what will be sent where, the caps and the
failure policy, then asks `[y/N]`, and writes the setting only on yes;
without one (opened to agents) it asks nothing, prints the same text as
what it authorised, and records `by: "agent"` in its answer and in a
`turned_on` line of the automatic journal (`ripples status` shows who last
turned it on). The setting is a file per cauldron,
`~/.cauldron/data/<env>/ripples/auto/<cauldron>.json` (owner-only, written
whole and renamed into place); no file means off.

- **Bound to one cauldron, never to its name.** The setting records the
  cauldron it was turned on for: the environment and the cauldron's id, the
  random id in its `cauldron.toml` that its MCP grant is bound to too (see
  [The cauldron's id](#the-cauldrons-id)). It is checked before every
  automatic run and every model call of one. If the cauldron is gone, a
  cauldron made again under its name is there (even one whose
  `cauldron.toml` names the same creation time), or the file was copied
  from another cauldron or environment, the setting is void: nothing runs,
  a dump's receipt says it is not taken, and `status` shows `automatic:
  void`, why, and how to clear it (`cauldron ripples off`). The cauldron's
  directory plays no part once it has an id, so a data root moved whole,
  to another place or another volume, keeps its settings on, and so does a
  copy of a whole data root restored elsewhere. `cauldron remove` turns automatic processing off for the cauldron
  and says so; `cauldron rename` turns it off too and prints the `on`
  command for the new name (an authorisation of automatic spend never
  follows a rename). A cauldron made again under an old name starts with a
  clean queue.

- **Only new dumps.** `on` records the newest dump the cauldron holds, and
  only dumps after it are processed automatically. Older dumps are
  processed only by hand. Turned off and on again, the mark moves to that
  moment.
- **Text dumps only, unless `--include-sessions`.** A session dump is then
  sent as its text view, as by hand.
- **The service.** The `ripples` service must be running; the installer
  does not start it (see [Ripples, by hand](#ripples-by-hand) for how).
  The `mcp` service tells it when a dump lands through it; it also looks for
  dumps still `received` when it starts and every minute, which finds dumps
  that landed while it was down and dumps `cauldron soup dump` wrote
  straight to the store. One dump at a time, oldest first, one dump per
  cauldron per pass, the cauldron served least recently first. One service
  per environment: a second one started on the same data refuses to start
  and names the first's pid. While an automatic run holds the service's
  one run slot, `cauldron ripples run` is refused `busy` with `held_by:
  automatic`; the slot is let go between dumps, so trying again in a moment
  gets it. While a run by hand or an evaluation holds it, a dump that lands
  waits, `status` says so (`waits_for.run_slot`), and it starts when that
  run ends.

**What is sent where, per backend.**

- *threads* (the default): the same bare completion as by hand, on this
  machine's Claude login (see [What leaves this machine](#ripples-by-hand)
  above): the dump's text, scrubbed, with the cauldron's regions, to
  Anthropic; threads keeps a copy of each call's prompt and answer in its
  own store. Opus first, one Opus retry when the answer is refused, or
  `--model`. A cauldron turned on before 0.1.17 without `--model` was
  turned on when the default was Sonnet; it runs on Opus now, which costs
  more per call (about twice the per-token price at Anthropic's API rates,
  and more of a subscription's usage limits). It is not moved silently:
  `cauldron ripples status` shows `default_changed` for it (what it was,
  what it is, the cost, and the command that keeps Sonnet, `cauldron
  ripples on <cauldron> --model sonnet`), and its first automatic run
  after the upgrade writes one `default_model_changed` line to the
  automatic journal. A cauldron turned on with `--model` keeps that model.
- *local inference* (`--resource local_inference`; `--backend local` is
  kept as an alias, as `--backend threads` is for `--resource claude_code`;
  `--model <name>` names the model, `qwen`): the `inference` service on this machine,
  over loopback; nothing leaves the machine. The text is scrubbed too,
  unless `on` was given `--no-scrub-local`.

**Caps.** As by hand, charged before each call: per dump, 3 calls and
200,000 input tokens across every run of it; per cauldron per UTC day,
1,500,000 input tokens or 30 dumps. Over a cap the dump stays `received`,
its listing shows `auto: {state: deferred, reason: budget, retry_after}`,
and it is tried again after midnight UTC, when the daily window resets (a
dump over its own cap is then deferred again with nothing sent, until you
run it by hand with `--force-budget`). The daily cap is counted per
cauldron, not per name: a cauldron made again under an old name starts its
day clean, and a renamed one keeps what it spent that day.

**When threads parks the call.** threads holds a call when every account it
may use is over its usage threshold, an account reached its limit, the
credit balance is spent, the login expired or one of its budgets tripped.
The ripple withdraws the call; the dump stays `received` with `auto:
{state: deferred, reason: threads_parked, park: <cause>, retry_after}`,
and the attempt is not a failed one. A call threads parked before it ran
(no tokens reported) is charged nothing and does not count against any
cap. After a park, no automatic run on threads, of any cauldron in the
environment, starts until the wait is over: 2 minutes, then 8, then 32,
then an hour at most, for as long as the parks go on in a row. A parked
account costs one withdrawn call per wait, not one per dump. `status`
shows the hold (`automatic.threads_hold`: since when, the cause, the dump
that set it, the next attempt) and marks each cauldron it holds (`held`).
When the wait is over, the cauldron served least recently is tried first,
so one whose calls keep being parked does not keep the others waiting.

**When the backend is busy.** A call the backend refused as busy (another
request holds the local `inference` service, as a run by hand or another
client does, or it is not ready yet; threads refusing it as busy or
overloaded) ends the automatic attempt at once: the dump stays `received`
with `auto: {state: deferred, reason: busy, retry_after}`, the attempt is
not a failed one and is charged nothing, and the next scan tries it
again.

**Failure.** A failed attempt (the model could not be reached, the call
failed or ended at once, as a `claude` that refuses its command line and
exits does, the service was stopped during it) leaves the dump `received` with
`auto: {state: retrying, failed_attempts, last_code, retry_after}`, and it
is tried again after 2 minutes, then 8. After 3 failed attempts, or at
once when trying again cannot help (the answer was refused after its retry,
the cauldron has no region, threads is too old, the scrubber ran out of
time), the dump is parked in state `failed` with `failure: {code, message,
attempts, what_to_do}`, whose message is a fixed sentence for the code. It
is never tried automatically again; `cauldron ripples run` still runs it by
hand, and a dump processed that way no longer lists the failure. Each
attempt is held to the dump's caps, so a failing dump costs at most what
any dump may. Every attempt and outcome is a line in
`~/.cauldron/data/<env>/ripples/auto.jsonl`: ids, codes, counts, times and
fixed reasons, never the dump's text, the model's answer or a backend's own
words (nor the end of a failed `claude`'s stderr that threads reports; a
run by hand shows it on the terminal). If that file cannot be written,
nothing is run until it can.

**Seeing it.** `cauldron ripples status` shows, per cauldron with a
setting: on, off or void, since when, the backend, and the queue (waiting,
running, deferred with the reason, retrying, failed with the reason,
session dumps not taken, the last ten processed), what holds its waiting
dumps (`held` by the threads hold, `waits_for` another run), and the
threads hold itself (`threads_hold`), with the spend today; it reads the
same from the files when the service is stopped (all but `waits_for`,
which only the running service knows). A dump's own listing
(`soup_dumps`, `soup_dump_get`, `cauldron soup dumps`) shows its state, and
once processed the run and the record ids. The dump receipt (`soup_dump`,
`soup_dump_session`, `cauldron soup dump`) says whether automatic
processing is on and takes that dump; `soup_dump` with `wait_secs` (and
`cauldron soup dump --wait-secs`), at most 120 seconds, waits for it and
answers the record ids.

**Turning it off.** `cauldron ripples off <cauldron> --env <env>` works
from anywhere, needs no terminal, and takes effect before the next model
call: a run in progress stops before its next call and before it would
write its records, and writes nothing more (an answer already received is
discarded and the dump stays `received`). Stopping the `ripples` service
stops it for every cauldron.

**Who can turn it on.** The owner acts' gate guards the command, not the
file: anyone who can write the data root can write a setting file (and a
binding that matches the cauldron, which is computable from its
`cauldron.toml`), just as they can write `grants.json`. The setting keeps a
session or a script from turning it on through Cauldron; it is not a
defence against someone who can already write your files.

#### The cauldron's id

New in 0.1.12. `cauldron create` writes a random 128-bit id into the
cauldron's `cauldron.toml` (`id`). A rename keeps it, and it moves with the
cauldron's directory, so a data root moved whole keeps it too; no command
copies it to another cauldron. MCP grants and the
automatic ripples setting are bound to it: a cauldron made again under an
old name has another id, even when its `cauldron.toml` names the old
creation time, and is opened by neither.

A cauldron made before ids is given its id by the first writer that opens
it: the `mcp` service before a call reaches a granted cauldron, `cauldron
mcp grant`, `cauldron ripples on` or `cauldron rename`. At that moment,
and only then, its grant is carried onto the id if the grant records the
cauldron's creation time, and its automatic setting if the setting records
its creation time and its directory. Anything that does not match then is
refused, naming the command that makes it again (`cauldron mcp grant` or
`cauldron ripples on`); `cauldron mcp grants` and `cauldron mcp status`
name such a grant before its first refusal.

#### The secret scrubber

What a ripple sends to a model (always through threads; on local inference
unless `--no-scrub-local`) and every string of the model's answer before it
is written are passed through a scrubber that replaces each match with a
typed placeholder, `<redacted:kind>`, and counts it by kind in the run
journal (a `redacted` line; never the text). An answer's records are
written with the placeholders in them; a match does not refuse the batch.
It matches:

- private-key blocks (`-----BEGIN … PRIVATE KEY-----`, PGP private key
  blocks, four or five dashes, any case), whole or cut short;
- JSON Web Tokens;
- keys and tokens with well-known prefixes: Anthropic, OpenAI, AWS access
  key ids, Google API keys and OAuth tokens, GitHub, GitLab, Slack tokens
  and webhooks, Stripe secret keys, npm, PyPI, Hugging Face, SendGrid,
  DigitalOcean, Shopify;
- the password in a URL (`scheme://user:password@host`), a URL's userinfo
  that is one long token (`https://TOKEN@host`), and a secret in a URL's
  query (`?api_key=…`, `&token=…`);
- the value of an `Authorization:` or `Proxy-Authorization:` header, and of
  a `Cookie:` or `Set-Cookie:` header (the whole value, a token inside it
  included);
- a secret on a command line: the value of a long flag whose name holds a
  credential word as one of its hyphen-separated parts (`password`,
  `passwd`, `pwd`, `passphrase`, `secret`, `token`, `credential`, `apikey`,
  `api-key`, `private-key`, `access-key`, `auth-key`, `account-key`), as
  `--password x`, `--admin-password=x`, `--db-password "x"`, `--client-secret
  x`, `--access-token x` or `--storage-account-key x`, but not a flag that
  names something else after the word (`--api-key-id`, `--password-file`,
  `--password-stdin`, `--token-url`, `--secret-name`, `--token-ttl`, and the
  others the scrubber lists), nor a value that is a path; `-pVALUE` after
  `mysql` and its kin, a quoted `-p'…'` after any tool, `sshpass -p`,
  `redis-cli -a`;
- the value assigned to a name holding `SECRET`, `TOKEN`, `PASSWORD`,
  `PASSWD`, `PASSPHRASE`, `PWD`, `PASS` (as a whole part of the name),
  `CREDENTIAL`, `API_KEY`, `ACCESS_KEY`, `PRIVATE_KEY`, `AUTH_KEY` or
  `ACCOUNT_KEY`, in any case: `.env` style (`NAME=value`), lower case and
  dotted (`password=…`, `db.password=…`), with spaces (`api_key = …`, a
  value with a digit or a sign in it), quoted (`"password": "…"`, a
  passphrase of any length, a key inside it included), or YAML-ish
  (`password: …`, words to the end of the line, or one capitalised word);
- any other run of 32 or more base64 or URL-safe characters that mixes
  upper case, lower case and digits and whose character entropy is high,
  standing alone or as one segment of a path; except a digest in its
  obvious context, which is left: base64 of exactly a digest's length after
  a digest label starting a word, `sha1`, `sha224`, `sha256`, `sha384`,
  `sha512` (with or without a hyphen after `sha`) or `md5`, followed by `-`
  (`sha256-…`: Subresource Integrity, lockfiles, Nix), `=` or `=:`
  (`sha-256=…`: the HTTP `Digest` headers; also `sha256=…`, `md5=…`, and
  after a dot, `api.sha256=…`), a go.sum `h1:` hash, and the body of an
  image, font, audio or video `data:` URI. Git commit ids, UUIDs and hex digests are lower-case
  hex and never matched by this rule.

Matches that overlap or touch are replaced as one: their union, under the
outermost match's kind, with each kind inside it still counted. A match is
never dropped for overlapping another, so a token inside a `Cookie:` value
or a key inside a quoted passphrase never lets the rest of the value
through.

A value that reads as code or a stand-in is left alone: a variable or a
template (`$X`, `<…>`), a call or a type (`read_password()`, `u32`), a
dotted path (`self.token`), a number given to a name one of whose parts
counts (`TOKEN_LIMIT=4096`, `MAX_TOKENS=1000`, `tokenTimeout: 30000`; a
number of three or more digits given to `ADMIN_PASSWORD` or `PASSWORD` is
replaced).

**It reduces the risk; it is not a guarantee.** A secret in a format it does
not know, shorter than 32 characters and not given to a name or a flag it
knows, written in words outside an assignment, split across lines, made
only of hex digits, glued to the word before it, or written with look-alike
characters (a Unicode hyphen, a full-width letter) passes through, and so
does one written after a digest label with exactly that digest's length.
Its test corpus (`services/ripples/tests/it/scrub.rs`) generates samples
of every format above and misses none, and leaves a list of look-alikes
untouched (among them the flags that name something else), and touches
none of its generated digests, commit ids and UUIDs in their usual places
(it replaced 100 of those 180 samples before the digest rule); planted
beside one another and inside one another in every pairing, about 34,000
texts, it leaves no run of 8 characters of any of them (before matches
were merged, 359 of 26,593 such texts left part of a secret);
on this repository's own docs and code, which hold no secret, it replaced
nothing in about a million characters of prose and about one string per
million characters of code when measured (mostly string values given to
names like `token` in tests). It never changes the stored dump: removing a
dump is still the way to get a secret out of a cauldron.

**Its time is bounded.** Every pattern runs in time linear in the text (1
MiB of adversarial input takes well under a second), and a run gives it a
time in proportion to the text (2 seconds plus 20 per MiB). If it runs out,
nothing is sent (or, for the answer, written): the run fails
`scrub_timeout`, and automatic processing parks the dump.

### Region locks

New in 0.1.14. A ripple reads the cauldron's regions, thinks for a while
(its model call), then writes records into some of them. It locks by
region, never the whole soup: **while it thinks it holds only the regions
its dump clearly points at, often none, and while it writes it holds the
regions its records go into, for that one write**. You, your Claude Code
sessions and the curator keep writing everywhere else in the same soup.

**What a ripple holds, and when.**
- **Before its model call**, a run declares the regions its dump's text
  clearly points at. No model is asked: each region is scored against the
  dump's words (its handle and the inside of its boundary, the text before
  `Outside:`; stop words and plural, `-ing` and `-ed` endings left out).
  A shared word counts by how rare it is among the regions: 1 for a word
  only that region uses, little for one every region uses. A region is
  declared at a score of 2 or more (two words that region alone uses, or
  the like) and at least half the best region's score; at most four, and
  never more than half the regions. On the plugin's starter regions file
  (four regions) an ordinary note declares one region or none; text made
  of every region's words declares two. It holds `write` on each declared
  region and `link` on each region above it, from then until its records
  land (let go in the same act) or the run ends any other way (a park, a
  cap, a failure, `off`: let go before the outcome is written; when the
  `mcp` service cannot be reached then, the ripples service lets it go
  when it next starts or runs, and it expires meanwhile).
- **When it writes**, in the one act on the `mcp` service's writer that
  writes the records, it takes every region its records go into (and
  `link` on the regions above them), declared or not: when another holder
  holds one of them, the put is refused `region_locked` and nothing
  lands. No record lands in a region the run did not hold at that moment.
- **Once ripples have held a region for 900 seconds within the last
  hour** (`CAULDRON_RIPPLES_REGION_HOLD_S`, counted from the ripples
  journal), a run that declares it is `deferred` (`hold_budget`) before it
  takes any lock or makes any call, and tried again once the budget frees
  up, so no dump's text can keep a busy region held hour after hour. (The
  run that crosses the budget finishes: a region can be held for up to
  one run's length past it.)

A hold is a row in the soup, `region-locks.json`, with the holder (the run
and its dump), what it is for, since when and until when. A row lasts 120
seconds and the run renews it while its model call is open (and while a
run by hand waits a few seconds for a busy backend); a row past its time
holds nothing, whatever happened to its holder, and no row is held more
than 900 seconds ahead of now, whatever it says (one that says more, from
a hand edit or a clock set back, is held 900 seconds from when it was
first read so, and written back that way).

**What a session sees when it writes into a held region.** `soup_put`,
`soup_link`, `cauldron soup import`, and the owner's approve and reject are
refused at once, with code `region_locked` and nothing written. A batch
(a `soup_put` with `partial: true` too, and one approve or reject over
many records) is refused whole when any of its records touches a held
region. The message reads like this:

```
region `R-2` is locked by a ripple (run <run>, drawing records from dump DM-7)
for placing the records drawn from dump DM-7, since 2026-11-18T09:12:04Z until
2026-11-18T09:14:04Z. Nothing was written. Try again in about 95 s (the lock is
let go as soon as that write lands or gives up, and at 2026-11-18T09:14:04Z at
the latest), or, if the records belong in another region, write them there.
```

and `detail` holds the rows and `retry_after_secs`. **What to do:** wait
about `retry_after_secs` and send the same call again, or write the
records into another region if they belong there; never re-place records
only to get around a lock. There is nothing to clean up: the lock goes by
itself. Writes into any region that is not held land as before.

A held region also holds the regions below it (`narrows`): a write into a
child of a held region is refused, naming the held one. A region above a
held one still takes new records, but not a change of its own header or a
move under another parent.

**Where to see it.** `cauldron ripples status` and `cauldron mcp status`
(and `soup_status` in a session) list the held regions per cauldron;
`cauldron soup regions` (and `soup_regions`) marks a held region
`locked`, and a region above a held one `locked_below`, each with its
holder, purpose, since and until.

**When a region changes under a ripple anyway.** Every region has a head
revision, read from the store each time: it moves when the region's
handle or boundary is rewritten, the region is retired or superseded, or
it is re-parented or given a child region. A member added, moved,
superseded or closed never moves it: the model is shown each region's
id, handle and boundary, never a member. A ripple's put carries the head
revisions it read, and is refused `region_changed`, nothing written, when
one of the regions its records go into, or one it holds, moved since.
The run then reads the regions again. When nothing the model was shown
changed, it sends the same records again with no new call; otherwise it
calls the model once more, its prompt saying which regions changed and
how. A second change leaves the dump `received`, tried again at the next
scan. A call whose answer was refused so (or refused `region_locked` at
the put) counts against the cauldron's daily caps but not against the
dump's own three calls, so other writers alone can never use them up. A
region the model was shown but placed nothing in is not checked: holding
every region to its revision would make any edit anywhere stop every
ripple, which is the whole soup again.

**A damaged lock table.** A `region-locks.json` that cannot be read
(truncated, not JSON, the wrong shape, another release's format, empty)
refuses every write, `rename` and `remove`, naming the fix: stop the
`mcp` service if it runs, then `cauldron soup recover --env <env>
--cauldron <name>`. Holding the soup's writer lock, `recover` moves the
file aside to `region-locks.json.damaged-<UTC time>` (the soup then holds
no lock) only when no ripple run of the cauldron is live in the ripples
journal; with one live it refuses, naming it, and changes nothing. When
it sets the file aside its output says so (`region_locks`).

**Crashes.** A ripples service killed while a run holds regions lets them
go when it starts again, from its journal; a hold of a run whose records
landed holds nothing; every hold expires. While a region is held, `cauldron
rename` and `cauldron remove` are refused, naming the holder and until when.

**Upgrade the `mcp` service with the command line.** A 0.1.13 `mcp`
service knows nothing of region locks: a 0.1.14 ripples service will not
write through one (its runs fail `mcp_too_old`, nothing sent or written,
naming the upgrade), and a 0.1.13 command line or `mcp` service writing
the store ignores the rows (see [Known limitations](#known-limitations)).

The ripples service still runs one dump at a time, so two ripples never
contend for a region today; the locks keep a ripple and your sessions
apart.

### Clusters and claims

A **cluster** is an area of the surface of a cauldron's soup: a name and a
boundary description saying what it covers. It **claims** the regions it
covers: any cluster may claim any region, and a region may be claimed by
many clusters. Regions are the soup's own unit: a region holds nodes (each
node sits in its regions) and regions nest. A cluster holds no node and does
not nest; it groups regions, the way an area of your work spans several
topics. A claim is a statement about the surface. It is not a lease on work:
it holds nothing, assigns nothing to anyone, and never expires. What does
hold a region is a ripple's region lock, taken and let go by the ripple
itself ([Region locks](#region-locks)); no session takes one.

A cluster's `boundary` is for whoever reads the surface: you, a session
choosing where a piece of work belongs, the curator proposing a claim. No
machine reads its wording (a region's boundary, by contrast, is what each
`in_region` note is meant to quote, and what a ripple's region scoring
reads), so it is not checked beyond its length. Make a **parent region**
(`narrows`) when the nodes themselves belong together under a wider topic;
make a **cluster** when you want a named view across regions that stay
separate, or that already sit under different parents.

Clusters live in the soup's second pool, `cauldron`, on their own published
schema, `cauldron@1` ([`schema/soup/cauldron-v1/`](schema/soup/cauldron-v1/README.md)):
one node type, `cluster` (`CL-<n>`: a `handle`, a `boundary` of 40 to 1,000
characters as a region's, an open `meta`, no state), and one edge kind,
`claims`, from a cluster to a region. The workspace schema, `workspace@6`,
is unchanged.

**Write a cluster** as a record of type `cluster`, beside workspace records
if you like, with `cauldron soup import` or `soup_put`:

```json
[
  {"id": "r1", "type": "region", "handle": "Packaging",
   "boundary": "Inside: how a release is packaged and signed. Outside: how it is built (R-2)."},
  {"id": "k1", "type": "cluster", "handle": "Shipping",
   "boundary": "Inside: everything that gets a release to the people who use it. Outside: what it contains.",
   "edges": [{"kind": "claims", "to": "r1"}, {"kind": "claims", "to": "R-2"}]}
]
```

```sh
cauldron soup import shipping.json --env prod --cauldron kb --remint --dry-run
cauldron soup import shipping.json --env prod --cauldron kb --remint
```

The batch is one write, all or nothing: the region, the cluster and both
claims land together, or nothing does. A `claims` edge names a region of
the batch by its label, or a region the soup holds by its id (`R-2`, or
`R-2@ws`). A claim of a node that is not a region is refused.

**Claim, or release a claim**, one at a time:

```sh
cauldron soup claim CL-1 R-3 --env prod --cauldron kb [--note "only its install half"]
cauldron soup claim CL-1 R-3 --env prod --cauldron kb --release
```

From a session, `soup_claim {cluster, region, release?, note?}` (it needs a
grant with `write`, and is audited like every write). Both are idempotent:
claiming what is claimed prints `already-claimed`, releasing what is not
prints `not-claimed`, and neither writes. A note is at most 1,000
characters, as every edge's note now is at the door (a longer one is
refused with nothing written; one stored before this release reads back
cut to 1,000, named in `truncated`). A claim touches the region it
claims, so while a ripple holds that region it is refused `region_locked`
at once, as any write into it is ([Region locks](#region-locks)).

**Read them.** `cauldron soup region R-3` (and `soup_region`) lists the
clusters that claim the region under `clusters`. `cauldron soup nodes --type
cluster` lists the clusters, each with the regions it claims. `cauldron soup
get CL-1` answers the cluster with its `claims`. `cauldron soup search`
matches cluster handles and boundaries too. `soup_status` reports them
separately, under `clusters` with `cluster_schema: "cauldron@1"`; its
`total` and `counts` are the workspace records only, as through 0.1.15.
`cauldron soup changes` (and `soup_changes`) reports a new cluster as
`create`, a claim as `link` and a release as `unlink`, on the same cursor as
every other write. `unlink` is new in this release, and the set of `op`
values can grow again: a program reading the change feed must ignore an op
it does not know (or read that change's ids again), never fail on it.

**Waiting for a change.** `soup_changes` takes `wait_secs` (0 to 60, with
`since`): the call answers as soon as anything lands after the cursor, or
when the wait ends with nothing (the same cursor back). A write through the
`mcp` service wakes it at once, a write by another process within a second;
the grant is checked again each time it wakes, and the wait holds no lock.
A wait ends as soon as its caller hangs up. At most 16 calls wait at once,
and at most 4 of them one session's; one more answers at once with
`waited.ended: "not-waited"` and `retry_after_secs`, and the stdio bridge
then waits that long and asks again, backing off, within the call's
`wait_secs`. `cauldron soup changes --since <cursor> --wait <secs>` does the
same from a shell (it reads the store itself, so it is never refused a
slot).

**The whole history, and what each write did.** Every write a soup has
landed is kept, from its first. That is the first write of THAT soup: a soup
made by an import or a migration starts its history at the import, and a
cauldron removed and made again starts a new one. Every `soup_changes`
answer carries `start`, the cursor before that first write: pass it as
`since` (and follow `cursor` while `more`) to read the whole history, oldest
first. `detail: true` (`cauldron soup changes --detail`) adds to each soup
change `writer`, who wrote it (`{class: "agent", thread, dispatch}`,
`{class: "ripple", kind, run_id, step_id}` or `{class: "core_mechanical",
operation}`), and `deltas`, what it did, in order: `create` (pool, id, type,
state, the names of its fields), `set` (a field's path), `link` and `unlink`
(from, kind, to), `seal`. A record that supersedes another shows that edge as
a `link` of kind `supersedes`. Deltas name fields and edges, never a value or
a note: read the record with `soup_get` for those. `writer` is the writer's
own labels, as it gave them: `thread` is an agent's `--agent` label or its
MCP client and session, and `dispatch` is free text from the writer (a
`cauldron soup import` puts its input file's name there). At most 50 deltas
are listed per change, with `deltas_count` the total. This reads the record
every release since 0.1.6 has written, so it works on any existing cauldron;
nothing new is stored. An older service refuses `detail` as an argument it
does not take (`usage`).

**How long a call takes.** `max_chars` bounds a call's work as well as its
answer: the changes are built only until the answer is full, then `more` and
`cursor` say where to read on. A small `max_chars` is a quick call; to read a
long history, follow `cursor` with the bound you can take in at once. Each
call opens each store once, whatever its `limit`.

**A soup restored from a copy.** A cursor names a write, not only a position:
its last part is a short mark of the writes at its counters. A soup restored
from a backup copy (or otherwise replaced) reuses its counters for other
writes, so a cursor taken before the restore is refused as `cursor_unknown`
("a cursor of another history of this cauldron") as soon as the write it
names is not this soup's; its holder reads the soup again, from `start` or
the current cursor, and never skips a write silently. One still ahead of the
restored soup is `cursor_stale`, as before. A cursor answered by an earlier
release (four parts) is read without that check, and a service of an earlier
release refuses a cursor of this release as `cursor_unknown`.
`cauldron merge --undo` is such a restore: it puts the target back from its
snapshot, so the merge's writes leave the history, the counters go back, and
a cursor taken after the merge is refused the same way (`cursor_stale` while
the target is behind it, then `cursor_unknown`).

**Older cauldrons and older releases.** A cauldron made by 0.1.4 to 0.1.15
has no cluster pool. It gets one on its first cluster write, as one additive
act under the writer lock: nothing in the store is migrated or rewritten. A
store with clusters still opens, reads and writes under 0.1.14 and 0.1.15,
whose ordinary reads do not see clusters (its `soup_region` answers `clusters:
[]`, its `soup_get CL-1` answers it missing, and its `soup_claim` answers
`unsupported`); its `soup_changes` lists the cluster writes by id, and its
command line reads and writes the cluster pool when asked for it by name
(`--pool cauldron`; see [Known limitations](#known-limitations)). A claim
writes no workspace node or edge; the spine records the write's bookkeeping
(which parts of it have landed) in each pool it touched, `ws.db` among
them. A ripple writes no cluster and no claim in this release: its batch is
refused if it holds one.

### The Summary tab

The Summary tab (the main bar's last, F10) shows, for each cauldron
of the environment, where it stands, read from its own soup and stores and
never written: what waits on you (records a ripple wrote that nobody has
reviewed, by dump, and the open questions); the dumps by state; the ripple
runs that may be live and the region locks held; the soup by type and
state; and the last writes and dumps, with who wrote each. Nothing on it is
generated.

**It is a poll, not a subscription.** No soup shape exists to subscribe to
yet (the streaming half of issue #7), so the page looks every 2 seconds. A
look reads nothing unless something moved: it lists the environment's
cauldrons and looks at six files per cauldron (the soup's and the dumps
store's spine files and their logs, the region-lock table, the ripples
journal). A write, a dump, a lock taken or released, a run's journal line,
a lock running out and a run's process ending all show within a look, with
no key; `r` reads everything again at once. With nothing changing, the page
costs a directory listing and a few file looks every 2 seconds.

### Grammars and pools (ontologies)

A cauldron's soup is a knowledge graph that holds **several grammars side by
side**. A grammar (an ontology) says which node types exist, their fields
and states, and which edges may join them. Each grammar has a **kind** and a
**version**, written `kind@version`, and lives in its own **pool**: a file of
the soup (`<pool>.db`) with the grammar pinned inside it. Every node is
stamped with the version it was written under, and a registered version never
changes: a changed grammar is its next version (below), and a record keeps
the version it was written under.

Edges cross between grammars **by kind, from the source**. An edge kind is
declared by the grammar of the node it leaves, and it may name a type in
its own pool or a type of another kind ("reach"). The far pool is never
asked: the source grammar alone decides what it may point at.

Every soup is made with two built-in grammars:

| Pool | Grammar | What it holds |
|---|---|---|
| `ws` | `workspace@6` | regions, viewers and the ten content types (decision, task, question and the rest); its edges stay inside the workspace kind |
| `cauldron` | `cauldron@1` | clusters; its `claims` edge reaches across to `workspace` regions |

A third built-in grammar, `dumps@1`, is the dumps store's, which sits
beside the soup rather than in it; the store's first `dump-remove`
re-pins it to `dumps@2`. The published files of each built-in grammar
are in [`schema/soup/`](schema/soup/).

**Your own grammar.** From this release, a cauldron can also hold
grammars you write. A grammar file is the published `grammar.json` shape
with `"format": "cauldron-grammar/1"` added; its JSON Schema is
[`schema/soup/grammar.schema.json`](schema/soup/grammar.schema.json), and
[`schema/soup/examples/reading-list.grammar.json`](schema/soup/examples/reading-list.grammar.json)
is a worked example: books and authors, with books pointing at workspace
regions, decisions and questions.

```sh
# judge the file, writing nothing (add --env/--cauldron to judge it against a cauldron)
cauldron soup grammar check reading-list.grammar.json --env prod --cauldron kb
# register it as a new pool: an owner act, run at a terminal
cauldron soup grammar add reading-list.grammar.json --env prod --cauldron kb
# the pools the soup holds, and one pool's grammar
cauldron soup grammar list --env prod --cauldron kb
cauldron soup grammar show reading-list --env prod --cauldron kb
```

**Writing one.** The file, key by key (every key not listed is refused by
name, never ignored):

```json
{
  "format": "cauldron-grammar/1",
  "kind": "recipe-book",
  "version": 1,
  "node_types": {
    "recipe": {
      "id_prefix": "RC",
      "states": ["draft", "tested"],
      "fields": {
        "handle": {"required": true, "kind": "text", "min_chars": 1, "max_chars": 235},
        "body":   {"required": false, "kind": "text", "max_chars": 10000},
        "serves": {"required": false, "kind": "integer"},
        "meta":   {"required": false, "kind": "object"}
      }
    },
    "ingredient": {
      "id_prefix": "IN",
      "fields": {"handle": {"required": true, "kind": "text", "min_chars": 1, "max_chars": 235}}
    }
  },
  "edge_kinds": {
    "uses": {
      "from": [{"at": "local", "node_type": "recipe"}],
      "to":   [{"at": "local", "node_type": "ingredient"}],
      "fields": {"amount": {"required": false, "kind": "text", "max_chars": 50}}
    },
    "for_task": {
      "from": [{"at": "local", "node_type": "recipe"}],
      "to":   [{"at": "reach", "kind": "workspace", "node_type": "task"}]
    },
    "supersedes": {
      "from": [{"at": "local", "node_type": "recipe"}],
      "to":   [{"at": "same_as_source"}],
      "at_most_one_per_from": true
    }
  }
}
```

- `kind` (with a hyphen) and `version` (1 or more) name the grammar;
  `pool`, optional, names its pool (else the kind does).
- A **node type** has `id_prefix` (1 to 6 capital letters or digits,
  starting with a letter), `fields`, and optionally `states` (a closed
  list: a record's `state`, when it has one, is one of them),
  `required_edges_at_mint`
  (`{"<edge kind>": <minimum>}`: edges a record must be written with) and
  `required_at_mint_any_of` (alternatives of the same, with fields).
- A **field** has `kind` (`text`, `integer`, `boolean`, `object` or `any`),
  `required` (at creation), and, for text, `max_chars` and `min_chars`.
- An **edge kind** has `from` and `to`, each a list of endpoints:
  `{"at": "local", "node_type": "<a type of this grammar>"}`, `{"at":
  "reach", "kind": "<another kind>", "node_type": "<its type>"}` (`to`
  only), or `{"at": "same_as_source"}` (`to` only: the type the edge left).
  It may have `fields` (as a node type's), `at_most_one_per_from` and
  `at_most_one_per_to` (at most one such edge leaves, or arrives at, a
  record; `at_most_one_per_to` not on an edge that reaches another kind).
- **A record is never written over.** A write creates; its fields and
  state never change after. Its edges and citations can be changed
  (`cauldron soup link | unlink | cite`, `soup_link`, `soup_unlink`,
  `soup_cite`), but a new version of a record is a new record with a
  `supersedes` edge to the old one, so declare a local `supersedes` edge
  (as above) for any type whose records will change.

The rules a user grammar meets (`check` names each one it breaks, with
where in the file):

- **Its kind has a hyphen** (`reading-list`, not `reading`). No built-in
  kind ever will, so the two can never collide. Its pool is named after
  the kind unless the file or `--pool` names it, and has a hyphen too.
- **Every type has an `id_prefix`** (ids are `BK-1`, `BK-2`, ...) **and a
  `handle`**: `{"required": true, "kind": "text", "min_chars": 1,
  "max_chars": <at most 235>}`, which reads, search and the change feed
  show. A `body`, if declared, is text of at most 10,000 characters; a
  `meta`, if declared, is an object (it carries `meta.cites`, and a type
  without it takes no citation). These field names are reserved and never
  declared: `id rev schema_version created_tx sealed state type edges
  unreviewed pool provenance label`; an edge field is never named `kind`,
  `to`, `from`, `from_pool`, `note`, `rejected` or `unreviewed` (the keys
  reads print an edge with).
- **Type names and id prefixes are used once per cauldron**, built-in ones
  included: a record goes to its pool by its type, and an id names no
  pool.
- **Its edges** may point at its own types, at the workspace's region and
  content types (not `viewer`), or at a type of another user grammar the
  cauldron already holds. They may not reach clusters or dumps, and may not
  be named `in_region` or `claims`; another built-in edge name (such as
  `supersedes` or `relates`) is allowed only for an edge that stays in its
  own grammar, so an edge to the workspace needs a name of its own
  (`for_task` above, not `relates`). A built-in grammar cannot point at a
  user grammar's records.
- **The file is untrusted input**: at most 256 KiB, nested at most 8 deep,
  names held to fixed character sets, no patterns of any kind, at most 64
  types and 64 edge kinds, at most 8 user grammars per cauldron, no count
  cells. A key the format does not know is refused by name, never ignored;
  a key named twice in one object is refused (`duplicate_key`); a leading
  UTF-8 byte order mark is skipped.

Registering is an owner act, like `cauldron mcp grant`: it runs at a
terminal, or where the owner opened `grammar` under owner_acts (`cauldron
owner-acts open --only grammar`; [Who may act for the
owner](#who-may-act-for-the-owner)). While the `mcp` service holds the
soup, `grammar add` is sent to it and made through its own handle (the
answer says `forwarded_to`): its sessions write the new types at once,
and no grant changes. There, an agent's add (no terminal) is taken only
where the owner's recorded owner_acts choice opens `grammar`; the
`CAULDRON_OWNER_ACTS` variable alone does not reach the service. A service
older than this release cannot take the add; the refusal then says to
stop it, add and start it (`cauldron --env prod stop mcp`, the add,
`cauldron --env prod start mcp`), which changes no grant. Do not revoke
and grant again instead: a new grant has the default scopes and no
projects. Adding the same grammar again changes nothing. No MCP tool
registers a grammar.

**Writing and reading its records** works as for any record. A record of
a user type goes to its pool by type, alone or in a batch with workspace
records, all or nothing:

```json
[
  {"id": "a1", "type": "author", "handle": "A. Writer"},
  {"id": "b1", "type": "book", "state": "reading", "handle": "A book about graphs",
   "edges": [{"kind": "written_by", "to": "a1"}, {"kind": "about", "to": "R-1", "why": "it shaped the region"}]}
]
```

`cauldron soup import` and `soup_put` land it, and the answer names the
user pool each such record went to; `soup get BK-1` and `soup_get` find it
by id (the record says its `pool`; written back, that key is dropped and
named in `ignored`, so a record read can be written back as read; a
record holding a name the pool's current version retired is written back
with the new names, since a write is judged by the current version);
`soup nodes --type book` and `soup search ... --type book` (and
`soup_nodes`, `soup_search`) read its pool; `soup_status` lists every pool
under `pools`, each with its kind, version, `origin` (`builtin` or
`user`), types and prefixes, and a user grammar's `digest`. A bare
reference such as `R-1` or `BK-1` finds the record in its own pool;
`<ID>@<pool>` names it outright, in an edge's `to`, in `soup get`, and in
`soup link | unlink | cite` (a record of another pool than the one named
is refused `wrong-pool`).
`soup link`, `unlink` and `cite` (and their tools) change a user record's
edges and citations as its grammar allows; an edge from a workspace record
to a user record is refused (`no-edge-into-a-user-kind`). A user record is
in no region, so `--region` (`region`) with a user type is refused, saying
so. The owner's review flags stay the owner's on user records too.

**What points at a record.** `soup get <id> --edges-in` (`soup_get` with
`edges_in: true`) adds each record's `edges_in`: the edges that arrive at
it from every pool (`from`, `kind`, `from_pool` when another pool, the
edge's note and fields, and `unreviewed: true` or `rejected: true` when
its source is), at most 500 (`edges_in_total` says when there are
more); the key is dropped when the record is written back. An edge names
one version of a record: when a record is superseded, the edges other
records hold into the old version stay on it (no record changes once
written), so a reader takes `superseded_by` from there to the current
version, and a writer that wants an edge on the new version writes it.

**The spine records each user pool.** When a grammar is added, the
soup's spine records the pool's name, kind, version and digest, and from
then on every pool file is judged against that record each time the soup
is opened or a read reaches a user pool:

- a user pool file whose pin is not the registered grammar (any hand edit,
  a kind changed to a word with no hyphen included), a pool file the spine
  never registered, a removed pool's file put back, and a `ws.db` or
  `cauldron.db` declaring a user pool's type or prefix are refused, naming
  the file that is wrong;
- a user pool file must be the file this soup's spine wrote to (every write
  is recorded in both): another cauldron's file, a file that will not open,
  and an older copy are refused, each with its way out;
- until then every open of the soup for writing is refused (a command
  line's write, or the `mcp` service's first write after it starts); reads
  of the workspace's own records still answer, and `cauldron soup grammar
  list` shows each pool's problem. A service that already holds the soup
  when a user pool file is swapped under it refuses writes and reads of
  that pool at once, and keeps writing the workspace until it restarts.

What to do:

- **A damaged user pool file, or one restored alone from a backup.** Put
  back the file this cauldron wrote. A copy older than the pool's last write
  (a backup taken before it) is taken only by `cauldron soup grammar rebind
  <pool> --env prod --cauldron kb`. Without `--yes` it names the writes the
  copy lacks, the ids of the records they made and the edges other pools
  hold into them; with `--yes` (the owner's act) it records them as lost.
  Those records are gone from the soup, and this release never mints or
  writes their ids again (an older release's `soup import --pool <pool>`
  with an explicit id does not know the list and can write one; this
  release then reads it as a new record, and `cauldron soup grammar list`
  names it under `lost_ids_written_again`). `rebind` refuses a copy whose
  pin differs, one holding a write or a record this soup's spine never made
  in the pool (another cauldron's file, whatever its write log says), and
  one with a write in flight. Restoring the
  **whole soup directory** (spine and every pool) from one backup also
  works, and loses nothing that backup holds.
- **A pool file moved out of the soup.** The rest of the soup still opens,
  including pools whose edges reach it (their edges into it point at nothing
  until it is back). Its records cannot be read or written: a write or
  typed read of its types is refused, naming the missing file, and `soup
  get` lists its ids under `pool_files_missing`. Its kind, types and id
  prefixes stay registered, so no other pool can take them and no id is
  ever minted twice; put the file back to use it again.
- **A grammar with a mistake.** `cauldron soup grammar remove <pool> --env
  prod --cauldron kb --yes` (the owner's act) removes a user pool that holds
  **no record** and that no other pool reaches. Its file is moved to
  `<soup>/.removed/`, never deleted, and the name can be added again (also
  after `rebind` recorded every record of it as lost; their ids stay lost
  and the next one minted goes past them). A pool
  with records is not removed, since a record is never deleted and its id
  must keep naming it: add the corrected grammar as its next version
  (below). While the `mcp` service holds the soup, `remove` is sent
  to it as `add` is. `rebind` needs the service stopped (`cauldron --env prod
  stop mcp`, `rebind`, `start mcp`; no grant changes).

**A new version of your grammar.** A grammar file of a kind the cauldron
already holds, with `version` one more than the pool's, is that grammar's
next version. `check` with `--env`/`--cauldron` judges it against the
version before it and lists what it adds and what it retires (`version_of`);
`add` (the owner's act, as for a first version) adds it to the same pool:

```bash
cauldron soup grammar check reading-list.v2.grammar.json --env prod --cauldron kb
cauldron soup grammar add   reading-list.v2.grammar.json --env prod --cauldron kb
cauldron soup grammar list --env prod --cauldron kb          # each pool's `versions`
cauldron soup grammar show reading-list --version 1 --env prod --cauldron kb
```

**The first second version in a soup is permanent.** From then on 0.1.23
and every release before it can no longer write to that soup, and there is
no way back: a version is never removed, the soup's spine stays at schema
version 2, and a pool with more than one version cannot be removed (see
"Older releases and a second version" below). `check` says so (`permanent`);
`add` says so before it writes anything and asks `[y/N]` at a terminal;
without a terminal it is refused, writing nothing, unless `--yes` is given
(for scripts), and it prints the command with `--yes`. A soup already past
the fence is not asked again.

No record is rewritten, ever. A record keeps the version it was written
under, and reads show it: a user grammar's records carry `schema_version`
in `soup get`, `soup nodes` and `soup search` (and `soup_get`,
`soup_nodes`, `soup_search`); `grammar list` and `soup_status.pools` list
each pool's versions with how many records were written under each
(`records`) and how many the store stamped with each (`stamped`). The two
differ only for copies a merge carried: such a copy reports the version it
was written under in the source, and `merged.stamped_version` the version
the target stamped it with when it landed (whether a copy should be stamped
with its source version instead is an open question). A record that holds
a name the pool's current version retired lists it in `retired_names`, with
its live name (in `soup get` and `soup_get`; `soup nodes` and `soup search`
show `schema_version` only). New
writes are judged by, and stamped with, the newest version. A record moves
to the new version only by being superseded: write a new record (under the
new version) with a `supersedes` edge to it; the old one stays as it was,
`superseded_by` the new one. A `supersedes` declared `same_as_source` (as
in the examples) joins records of one type only, so when a version renames
a type, let the new type point at the old one, or its stored records can
never move:

```json
"supersedes": {
  "from": [{"at": "local", "node_type": "book"}, {"at": "local", "node_type": "writer"}],
  "to": [{"at": "same_as_source"}, {"at": "local", "node_type": "author"}],
  "at_most_one_per_from": true
}
```

`grammar check` and `grammar add` say so in `notes` when a version renames a
type that no edge lets the new type point at.

What a version may change:

- **with no mapping:** a new type, a new optional field, a new edge kind, a
  new state, a new endpoint on an edge kind, a cap raised or a floor
  lowered, a required field made optional, a field widened to `any`, an
  at-most-one rule dropped, a mint rule dropped or loosened. Every record
  written before stays valid.
- **only with an explicit mapping:** a type, field, edge kind or state the
  new version no longer declares. The file says `"format":
  "cauldron-grammar/2"` and lists each in a `retired` block, removed (`{}`)
  or renamed to a name new in this version
  ([`reading-list.v2.grammar.json`](schema/soup/examples/reading-list.v2.grammar.json)
  renames `year` to `published` and `written_by` to `by`):

  ```json
  "retired": {
    "fields": {"book.year": {"renamed_to": "book.published"}},
    "edge_kinds": {"written_by": {"renamed_to": "by"}}
  }
  ```

  Fields and states are named `<type>.<name>`; the other keys are
  `node_types` and `states`. A retired name stays in the pool's pinned
  grammar (a retired field becomes optional), so every record that has it
  stays valid and readable as written; a new write that uses it is refused
  (`retired-type`, `retired-field`, `retired-state`, `retired-edge-kind`),
  naming the version that retired it and the new name. A retired name is
  never declared again. The mapping is recorded with the version (`grammar
  show`), and `retired_in_force` lists every name retired so far.
- **refused** (no mapping can make it safe, since a stored record could
  stop being valid): a kept field made required, its kind changed other
  than to `any`, its cap lowered or its floor raised; a new required field
  on a kept type; an id prefix changed; an endpoint removed; an at-most-one
  rule added; a mint rule (all-of or one-of) added or tightened; a mint
  rule that requires a retired edge kind or field (no new record could
  meet it: drop the rule, or move it onto the name's live name, which is
  taken at the same count; in a one-of rule, an alternative may also lose
  the retired name, and one that names a removed name may be dropped); a
  version under which a type can never be written (`type_unwritable`: a
  mint rule asking for more edges of a kind than the kind allows from one
  record, or for an edge whose every target is a retired type with no
  stored record, or, in a first grammar, only the type itself, which no
  record exists to be yet; a first grammar included; judged for every pool
  of the soup: a version that retires a type another pool's rule needs,
  with none of it stored, is refused naming that pool); renaming or retiring a name the code
  gives a fixed meaning (`name_has_fixed_meaning`: the edge kinds
  `supersedes` and `narrows`, a version may still add endpoints to them;
  the fields `meta`, `handle` and `body`), and renaming any other name
  into one of them (its stored data would not get that meaning: retire it
  as removed, and declare the name as new); and a version number that is not the next one. The way
  out is a new name with the old one retired.

Nothing is overwritten when a version is added. Every version's grammar and
mapping are kept in the soup's spine for good (`user_pool_versions`), the
pool file keeps its first pin as it was written and appends each later pin
(`pool_pins`; the newest is the pool's pin), and the spine's record of the
pool is left as `grammar add` wrote it. A pool with more than one version is
not removed.
A soup whose grammar has a second version is fenced from older releases,
permanently (below).

**Not yet:** removing a user grammar that
holds records, putting user records in regions (an edge to a region is a
plain link: `soup region` does not list it), ripples writing user records,
and publishing a user grammar's files (`soup_grammar`, `grammar export`).

**Merging, and user grammars.** `cauldron merge` carries a source's user
records when the target registers the same grammar at the source's version,
or at a later version of it (the target's history holds the source's version
exactly, by digest): every later version only adds, so each record is valid
there. Each lands as a new record of the target, written under the target's
current version, with `meta.merged_from` naming the record and the version
(`schema`) it was written under in the source; the type must declare `meta`.
Every other case is refused whole, before anything is written, naming the
pool, why, and the way out: a target that registers no grammar of that kind
(register it first, version by version: `grammar show <pool> --version <n>
--file > <file>` writes each version's file, which `grammar add <file>`
takes as it is), a target at an older version (add the
source's later versions to it first), two different grammars under one
`kind@version`, and a source record that nothing in the source supersedes
and that uses a name the target's grammar retired, in a version both hold
or a later one (it would land as a current record using a retired name).
The refusal prints the way out, and it works as printed: add the version
to the source if it lacks it, supersede the record there with one that does
without the retired name (or uses its new one), then merge. Superseding
needs an edge kind `supersedes` that leaves the record's type (or its
renamed type) and arrives at it. When the grammar has none, the refusal
says so and prints the edit as `grammar_fix`: the operations to apply to
`cauldron soup grammar show <pool> --file`, and the version number to give
the result. Add that version to both cauldrons, then supersede, then
merge. `grammar check` and `grammar add` note such a version in `notes`. A superseded record is carried as written, as history beside the
record that replaced it; a new write of the retired name is still refused
in the target. A source whose user pools are empty merges, and they are
listed as not carried. A target's own user pools are otherwise not touched
by a merge. Its undo is refused when a grammar or a version was registered
after the merge (below).

**Older releases.** A user pool is pinned exactly as a built-in pool is,
and the spine's record of it is three tables an older release does not
read (they do not move the spine's schema version), so 0.1.19 and earlier releases open
a soup that holds one and read and write its other pools as before. They
do not route user types: their `soup_put` and `soup import` refuse a user
record as a type `ws` does not know, their `soup get` answers its id
`missing`, and their `soup nodes --type book` is refused as an unknown
type. Their command line reads and writes a user pool only when it is named
(`--pool reading-list`), and then judges each record under the pool's
pinned grammar, as this release does; such a write does not know the ids
`rebind` recorded as lost (above). Their change feed lists user records
by id, type and handle.

**Older releases and a second version.** The first time a soup's user
grammar gets a second version, the soup's spine moves to schema version 2,
and 0.1.23 and every release before it refuse to write that soup at all,
permanently: there is no way back to schema 1 (0.1.21, 0.1.22
and 0.1.23 carry 0.1.20's spine, merge and undo code; the real 0.1.21,
0.1.20 and 0.1.19 were run through every verb against such a soup, and the
real 0.1.23 through its write verbs): an
import is refused as "not at rest … the spine is at schema version 2", their
`soup recover` and every other open for writing refuse to open it ("this
spine carries spine schema version 2 and this binary knows only 1"; their
text gives the one reason they knew, a tranche), and their `mcp` service
refuses every write to the soup, at any moment, including while an undo of
this release is cut short part way. What they do write, all of it:
- opening a database can leave SQLite's side files (`-shm`, and an empty
  `-wal`), which hold no data;
- their `cauldron merge --undo` takes the dumps store's writer lock first
  (rewriting `dumps/writer.lock`, which holds who has the lock and no data)
  and is then refused. For a merge this release made into a soup that
  already has a second version, that is all it writes ("merge MG-<n>
  recorded no snapshot to undo it from": the snapshot is recorded where
  only this release reads it). For a merge recorded before the soup's
  second version, it also leaves an undo marker, `merge-undoing.json`,
  before it is refused. This release never acts on such a marker: it does
  not finish that undo, and every write of this release is refused, saying
  what the marker is, until `cauldron soup recover --abandon-undo --env
  <env> --cauldron <name>` clears it (it moves the marker aside and keeps
  the merge);
- their `soup dump` and `soup dump-remove`, and their `mcp` service's
  `soup_dump`, write the dumps store, which is beside the soup and not
  versioned (a dump added, or a dump's text removed), as they would on any
  cauldron;
- their `cauldron rename` moves the cauldron's directory and rewrites its
  `cauldron.toml`, as on any cauldron, and that works: this release then
  finds the soup, recovers a merge or undo cut short there to the right
  end, and writes there.

A merge this release makes into such a soup keeps its journal and record
as `journal.v2.json` and `merge.v2.json`, names those releases do not read
(`journal.json` beside them is a stub they leave alone), so their `soup
recover`, `--abandon-merge`, `--keep-partial-merge` and `--settle-merge`
included, finds no merge of this release to abandon, settle or move, and
writes nothing while this release's merge is cut short.

An undo this release begins on such a soup keeps its marker under
`merge-undoing.v2.json`, a name those releases do not read, so an undo cut
short part way (killed, or its machine stopped) is finished only by this
release (`cauldron soup recover`, or its next write); an older release sees
no undo, and its writes are refused by the spine's schema version as at any
other time. Their reads still work and show
each record read by its id exactly as it is stored (0.1.20 routes user
ids; 0.1.19 reads a user pool only when it is named with `--pool`); they do
not show which version a record was written under. They know only the
pool's first pin, the one row of it they read (later pins are appended
where they do not look; nothing is overwritten): `grammar list` in 0.1.20
names the pool at its first version, its `grammar show` prints the first
version's grammar as if it were the pool's (names later versions retired
read there as live), and their `soup nodes` and `soup
search` of the pool leave out records of types a later version added
(asked by type, such a type is refused as one they do not know).
A soup whose grammars never had a second version stays at spine schema 1,
and older releases open it as before.

### Merging cauldrons

`cauldron merge <source> --into <target> --env <env>` copies one cauldron's
soup and dumps into another of the same environment, as one all-or-nothing
act, for when two projects converge or knowledge was kept in the wrong
cauldron (issue #9). Add `--dry-run` to see the plan and nothing else: it
is judged on a private copy of the target, and nothing is held or written.
`cauldron merge --undo <MG-n> --into <target> --env <env>` puts the target
back exactly as it was before that merge, and `cauldron merge --status
<MG-n> --into <target> --env <env>` says where a merge (or its undo) stands
(below).

**The plan is always printed first**, as JSON, and the merge prints the
same plan with what landed:

- `size`: the source's records (both pools), the ones a ripple wrote, its
  edges (and the ripple part's), dumps and their bytes, the fuel each of
  the merge's soup writes would spend, the estimated time and memory, and
  which budget, if any, it is over (`over`: records, time, fuel; below);
- counts by type in both pools, edges by kind, and the edges across the two
  pools (a cluster's `claims`);
- `id_collisions` (source ids the target also holds) and `id_map`: every
  source id is re-minted in the target, so no id collides and nothing is
  overwritten. Edges, `[[ID]]` links in bodies, and the ids a region's or a
  cluster's boundary or an edge's note names (whole tokens) are rewritten
  through it. After the merge the map is read back from what landed and
  saved as `merges/MG-<n>/id-map.json` in the target;
- `regions`, each with its boundary and its new id;
- `flagged`: a source region (or cluster) whose handle or boundary reads the
  same as one the target has. **Both are kept; nothing is folded together.**
  To keep one, supersede the other afterwards (from a session, `soup_link
  {links: [{from: <the one to keep>, kind: "supersedes", to: <the other>}]}`);
- `already_here`: the source's records and dumps that are already in the
  target (below), which are not carried again;
- `dumps` and `dump_map`: each dump is carried in its state (`received`,
  `processed`, `failed`, or the `removed` tombstone, which carries no text)
  under a new `DM-<n>`, and a record's `meta.cites` of a dump names the new
  id. Blobs are content-addressed: bytes the target already holds are
  shared, not copied twice;
- `review`: each record's review state there, how many decisions will and
  will not be carried and why (below), whether the merge is the owner act
  `merge` (`needs_terminal`, `owner_act`), and what a `cauldron` older than
  merging will show (`older_readers`);
- `not_carried`, each with why, and `blocking`, each with the fix.

**Nothing twice.** Each record and dump has an origin: the cauldron it was
first written in and its id there (kept in `meta.merged_from` by every
merge that carries it on). One whose origin the target already holds, whether
an earlier merge of this source brought it, it came by another route (`a`
into `b`, `b` into `c`, then `a` into `c`), or it is the target's own record
come back, is not carried again: the plan lists it under `already_here` with
the merge it came by, and every edge, link and cite that names it names the
target's copy instead. So merging a source again carries only what it gained
since; a merge with nothing new is refused (`already_merged`), and so is a
source with no record and no dump. A merge does
not change a record it does not carry: an edge a record already here gained
in the source since is listed under `not_carried`.

**Review state, as far as the source's own history vouches for it.** Every
carried record gets `meta.merged_from`: the merge, the source cauldron's
name and id, the record's id there, who wrote it there (`written_by`: a
ripple's run, or an agent, with when) and its review state there. A record a
ripple wrote that nobody decided is **unreviewed in the target too**: it is
in `cauldron ripples review`, marked `unreviewed: true` in every read, and
decided by `cauldron ripples approve | reject` there as any other. It lands
in a write of the ripple class (run `cauldron-merge:<MG-n>`), so a
`cauldron` older than merging (0.1.17 and before) lists it as unreviewed
too, since it decides that by the class of the write that created a
record.

An approval or a rejection is carried **only when the source's own write
history records it as a decision** and the record holds exactly the value
that decision wrote. A decision is the last write of that flag on that
record by one of: `cauldron ripples approve | reject | review
--interactive` or `cauldron soup approve` run at a terminal (`by: "tty"`);
the same commands run without one where the owner opened `approve` (`by:
"agent"`); or a session's `soup_approve` / `soup_reject` where the owner
opened it to sessions (`by: "agent"`). An agent's decision, made where the
owner allowed it, is carried exactly as a terminal's is. The write's
initiator and the flag's own `by` must agree, and its command must be one
of those. A decision a merge carried into the source counts too. Who
decided (`by`, the thread and, for a session, its id), how, when and in
which write go into `meta.merged_from.decision`, with the merge that
carried it and who ran that merge (`carried_by: {merge, by}`); the flag is
marked `carried_by_merge`. Any other flag (put there by editing the
cauldron's files, changed by hand since, or written by anything else) is
not carried: the record arrives without it (a ripple's record unreviewed),
with `meta.merged_from.decision_not_carried` saying why, and the plan
counts both kinds before anything is written. A record that claims
`meta.merged_from` though no merge created it arrives without that claim.
No route turns an unreviewed record into an approved one: no write but a
merge may carry `meta.merged_from` (below), a merge never writes a decision
the source's history does not hold, and merging `a` into `b` and `b` back
into `a` leaves every such record unreviewed.

How far this goes: the source's history is read from its own files, and
the spine does not authenticate who ran a write. Someone who can write the
source's files as your user can make a decision travel, as they could edit
the target directly; the boundary is your user account, as it is for every
owner act. What the check stops is a flag put or changed by hand, and
anything that is not one of the decision commands or tools.

**Carrying decisions is the owner act `merge`** (see [Who may act for the
owner](#who-may-act-for-the-owner)): it runs at an interactive terminal
(`by: "tty"`), or without one only where the owner opened `merge`
(`cauldron owner-acts open --only merge`, or `CAULDRON_OWNER_ACTS=merge`
in the environment of that `cauldron merge`; `by: "agent"`). A merge that
carries no decision is no owner act and runs anywhere the command runs
directly; a merge sent to the `mcp` service without a terminal is taken only
where the persisted setting opens `merge`, whatever it carries (the command
cannot know what the plan carries before it sends it, and the stricter rule
is kept). **Undoing the owner's merge is the same owner act**: a merge run
at a terminal, or one that carried decisions, is undone at a terminal, or
without one only where `merge` is opened (`not_a_terminal` otherwise); an
agent's merge that carried no decision is undone by anyone. The merge record
says who ran it (`by`), the spine thread its writes are recorded under
(`owner`, or `owner:agent`), and where the permission came from
(`allowed`).

Every write but a merge refuses a key named `merged_from`, in any casing,
dotted or nested (to 16 levels), anywhere in what it carries, and names it
(`refused: merged_from`, as `schema/soup/write-back.json` lists it): `soup
import`, `soup import-corpus`, a session's `soup_put` (its records and its
`cite`), `soup_link` (a list of links or one given flat), `soup_unlink`,
`soup_cite` (a citation added, or the match of one removed), `soup_claim`,
a dump's `cite`, and a ripple's batch. `meta.ripple` is written by a
ripple's write only, with one exception: a ripple's record whose decision
a merge carries lands in the merge's main write (an agent's) with its
`meta.ripple` as the source holds it, so it keeps naming the run that wrote
it; its `dump` citation stays its review trail (`soup_cite` leaves it alone,
as on any ripple's record).

`soup get` shows a merged record's `merged`: the merge, when, and the
cauldron and id it came from. A record read back and written as read drops
it (`merged` is in the write-back list's `ignored` keys).

**Not carried.** The source's MCP grant and its automatic ripples setting:
both are bound to the source's id, and the target keeps its own. A merge
never opens a cauldron to anything. The source itself: a merge is a copy,
the source is read and left untouched, byte for byte; removing it is
`cauldron remove`, separately. Its write history, ripple runs and spend
(who wrote each record and when are in `written_by`). A viewer for a role
the target already has (one viewer per role), the seal flag (records land
unsealed), and an edge to a pool a merge does not carry; each is listed.

**Refused while the source is busy.** The source must be held by no writer
(the `mcp` service holding it is named, with how to close it), have no
live ripple run and no held region lock. A source dump whose removal was
cut short (`removing`) blocks the merge, naming the `dump-remove` command
that finishes it. A region the target already holds that the merge writes
into (records of a region merged before) blocks the plan while a live
ripple run holds it there, naming the wait.

**The target's writer.** When nothing holds the target, the command line
writes it. When the `mcp` service holds it, the merge is sent to the
service as one seam line, `MERGE` from a terminal or `AMERGE` without one,
and lands through it (`forwarded_to` in the output), as `soup import`
does. Without a terminal the command line sends it, and the service takes
it, only where your persisted `owner_acts` setting opens `merge` for the
target (the variable never reaches the service); a service older than
`AMERGE` refuses it, so an agent's merge is never recorded as a terminal's.
Or close the target first with `cauldron mcp revoke` and merge directly. No
MCP tool merges.

**Size.** A merge lands the source's records as one write of the target's
soup, and that write's time and memory grow faster than the source; the
target refuses every other writer for most of it (an import is refused at
once, `locked`, naming the merge, with `retry_after_secs`; a session's write
through the `mcp` service is refused at once with `busy` and
`retry_after_secs`; reads go on). Measured on one machine
(Apple silicon, a release build, 200-character bodies, 100 dumps): 6.7 s
and 620 MB at 11,000 records; 14 s and 1.2 GB at 22,000; 24 s and 1.8 GB at
33,000; 55 s and 3.1 GB at 55,000; 15.6 s and 740 MB for 12,000 records of
which 10,000 a ripple wrote. Edges cost too: 5,000 records with 30 edges
each took 9.4 s and 1.1 GB, against 2.0 s and 290 MB with one. The size is
counted from the source's files before anything is held: records, the ones
a ripple wrote, edges (each part's own), dumps and their bytes, with the
estimated time and memory (edges beyond one a record and dump bytes
included). So by default **a source of more than 20,000 records** (both
pools together), **or one estimated to take longer than 20,000 ordinary
records would**, is refused before anything is read in full, held or
written (`too_large`), dry run included, with its size and the estimate;
`--allow-large` merges it anyway, after printing the estimate and that the
target refuses writes meanwhile. **A source whose write would pass the
soup's per-statement fuel** (about 3 a record and 5 an edge, for the main
write and the ripple part each, against 1,000,000, with 10% kept in hand)
cannot land as one statement at all, so it is refused up front whatever
the flag (`size.fuel.over`): before this check, such a merge held the
target for up to 25 minutes and then failed. Split it (move part of it
into another cauldron and merge each), or drop edges it does not need. A
refusal leaves nothing behind: the same source merges once it fits.

**The snapshot.** Before anything lands, under the target's writer locks
and before it opens anything of the target, the merge takes a snapshot of
everything under the target's directory that a merge can change: both pools
and the spine, the region lock table, the dumps store with every blob (a
session's transcript lives only in its blob), `merges/`, `events/` and
`cauldron.toml`. It leaves out the writer lock files, `tui/` and
`ripples/`, each named with why. Each file is checked against its original
by size and SHA-256, and the manifest (`manifest.json`) lists them all with
the file count and total bytes. On APFS each file is a clone
(copy-on-write), so a snapshot of a large dumps store costs almost no time
or space; elsewhere it is a byte copy. It is stored beside the cauldron's
directory as `cauldrons/<target>.<MG-n>-before-<UTC time>/` (no cauldron can
have that name), directories 0700 and files 0600. It holds a copy of the
target's dumps as they were, so `cauldron soup dump-remove` does not reach
it: move it away once you no longer need it. A snapshot cut short while it
was being taken (`cauldrons/<target>.taking-<pid>/`) is removed by the next
`cauldron soup recover`, and a complete one no merge used is listed there
(`snapshots_unused`), never removed.

**All or nothing.** The merge judges the whole batch through the target's
own door, takes the snapshot, stages the blobs it needs, and writes its
journal. Then it **holds** the target: its soup and its dumps store enter
the spine's durable halted state under a reason that names the merge and
`cauldron soup recover`. Every release honours that state, so any other
writer, of this release or an older one (CLI or `mcp` service), is refused
while the hold is on, across a crash too. This release's writers and the
`mcp` services print that reason; an older CLI says only that the soup is
not at rest (halted) and to run `cauldron soup recover`, which this
release's recover then settles. Then each dump lands (one write
each), then the records: one write of the soup (both pools) for all but the
records a ripple wrote that nobody decided, a second write (of the ripple
class) for those, and a third for the edges from the first's records to the
second's when there are any. The last of them lifts the soup's hold in the
same transaction; then the dumps store is let go, and the merge record
`merges/MG-<n>/merge.json` (who, when, the source's name and id, each write,
the snapshot) and the id map are written. Every id they record is read back
from what landed, never taken from the plan.

A merge cut short is never left stuck. Until it is resolved, every writer of
this release refuses, naming `cauldron soup recover --env <env> --cauldron
<target>` and what it will do, and every read of the target (`soup get`,
`nodes`, `search`, `region`, `regions`, and the same tools through the MCP
door) carries `merge_pending`, since it may show part of the merge.
`recover`:

- **abandons** a merge cut short before it held the target (nothing of it
  landed; what was written meanwhile is kept): run the merge again;
- **finishes** one that held it, exactly once: the target then holds exactly
  what an uninterrupted merge leaves;
- **puts the target back** from the snapshot when it cannot finish it (a
  staged blob lost, say), safe because the hold kept every other writer out
  since the snapshot was taken, and says so and why. What the merge had
  landed is moved into the snapshot's directory, not deleted;
- with `--abandon-merge`, does not finish it: it lifts the merge's hold and
  lists what of it landed, which stays. This is the way out when recover
  can neither finish the merge nor put the target back (its snapshot and
  its staged blobs both gone), so the cauldron never stays refusing every
  writer. It also sets aside a merge journal that cannot be read
  (`journal.json.damaged-<time>`) and lifts a merge's hold that no journal
  names any more; every writer and `recover` refuse such a cauldron naming
  `--abandon-merge`.

Cut short before its journal, the target is unchanged; `recover` sweeps the
blobs it staged. The hold is lifted by the merge's last soup write, so a
merge cut short after that write (before its record was written) is not
held, and an older `cauldron` can write to the target until `recover`
finishes the record; the undo below then sees that write and leaves it.
While the `mcp` service holds the target, `recover` is refused: the service
does not finish a merge (an older one does not know merges at all), so
close the target to it (`cauldron mcp revoke`) or stop it, then recover.

**Undo.** `cauldron merge --undo <MG-n> --into <target> --env <env>` puts
the target back exactly as the snapshot holds it, file for file, **only if
the target holds nothing but what it held when the merge began and the
merge's own writes**. It compares the snapshot's content with the target's
now, reading both through connections that cannot write, and leaves out
exactly the merge's writes: its soup writes (each part), the records they
created and the edges from or to them, the dumps it carried (found by the
`meta.merged_from` it gave them) and their writes, the blobs only those
dumps name, and its own `merges/MG-<n>/`. Every other record, edge, dump,
write of either store, blob, region lock table entry and file must be as
it was, and so must every user grammar the soup registers, each of its
versions and pins, and its `rebind` and `remove` records (a merge never
registers a grammar, so a `grammar add` of a pool or of a pool's next
version after the merge refuses the undo, naming it; 0.1.20 did not
compare these, and its undo removed a grammar registered after the merge
that held no record yet). Anything else refuses the undo (`changed_since`), changing nothing,
and lists what differs by kind, count and id, never text
(`changed_outside_the_merge`), so a write made after a crash and a
recover, by an older `cauldron` too, is never removed. The refusal says how
to see those writes (`cauldron soup get <ids>`, or `cauldron soup changes`).
What can be done safely then: keep the merge and hide what you do not want
of it by writing a record that supersedes it (`reject` takes only records a
ripple wrote; the id map names exactly the merge's records). Undoing the
merge while keeping the later writes is not offered: a later write can name
the merge's records (an edge, `supersedes`, a citation, a `[[link]]`), and
writing it again onto the target as it was would give it another
transaction and other ids, so it would not be the same write. To lose the
later writes instead (and write them again by hand), with nothing writing
to the target, move its `soup/`, `dumps/` and `merges/` aside, then copy
everything under the snapshot's `files/` in their place. A cauldron renamed
since the merge still undoes: the manifest's name is left out of the
comparison and keeps the new name.

An undo is **resumable**. It checks the snapshot whole first, then writes a
marker (`cauldrons/<target>/merge-undoing.json`, beside the stores it puts
back, and a copy in the snapshot), then holds both stores as a merge does
(every writer of any release is refused; this release's and the services'
refusals name the undo, an older CLI's says the soup is halted and to run
`cauldron soup recover`), looks again under the hold, records every file of
the target with its digest (and the snapshot's), and only then puts files
back: the dumps store with its spine file last, then the soup with its
spine file last, then the rest, the merge's record last. A file is put back
or moved aside only while it is exactly as recorded when the undo began;
one something else wrote after that (to a store the undo had already put
back whole) is left as it is and listed (`restored.kept`). Cut short, the
undo is finished by running it again, by `cauldron soup recover`
(`merge_undo` in its output, outcome `undo-finished` when there was nothing
else to do), or by the next writer of this release that opens the target,
`cauldron merge` included (which finishes it, then writes), **as long as
its snapshot is there and whole**; until then reads carry `undo_pending`,
and `cauldron status` lists it with the command that finishes it. Between
the dumps store being put back and the soup (a moment, or until the undo
is finished), a read can show the soup's merged records citing dumps that
are no longer there, and an older `cauldron` can write a dump to the
store already put back (the undo then keeps it, listed); both end when the
undo is finished, or when `--abandon-undo` returns the cauldron to the
merged state (it refuses over such a later write unless told to set it
aside). It is refused while the `mcp` service holds the target.
What it replaces, the merge's record with it, is moved beside the cauldron
(`cauldrons/<target>.<MG-n>-undone-<time>/`), not into the snapshot and not
deleted, and an `undo.json` in the snapshot says what was done.

**When an undo cannot be finished.** Its snapshot moved, deleted or
changed, or its marker unreadable: every writer, `recover`, the undo again
and a new merge refuse, naming both ways out. Put the snapshot back exactly
as it was and run `cauldron soup recover`, which finishes the undo; or keep
the merge with **`cauldron soup recover --env <env> --cauldron <target>
--abandon-undo`**. That ends with the cauldron **exactly as the merge left
it**, soup, dumps and the merge's record alike, or refuses and changes
nothing; it never leaves one store from each side. It lists the cauldron's
files before it opens anything, and never counts what SQLite or a reader
leaves beside a database (`-shm`, an empty `-wal`) or the undo's own
temporary copies as a write. Every file the undo had already put back is
returned from the `-undone-` directory (which is why that lives outside the
snapshot), all parts or none. A file written by something else after the
undo put its store back makes it refuse, listing them, unless you add
`--set-aside-later-writes` (they are moved into the abandon directory, not
deleted). It is refused for an undo that **can** still be finished (its own
marker readable, its snapshot whole), pointing at `recover`, unless you add
`--lose-undo`, which says what it gives up. Like the merge and the undo, it
is the owner act `merge` when the merge or the undo was the owner's
(`not_a_terminal` for an agent unless `merge` is opened), and so is
`--abandon-merge`, which also refuses a merge `recover` can still settle
unless you add `--keep-partial-merge`. It lifts the undo's hold, sets its
marker aside (`cauldrons/<target>.<MG-n>-undo-abandoned-<time>/`, with what
it replaced and an `undo-abandoned.json`), and says what it did
(`end_state`) and whether the merge can still be undone. A run of it cut
short is finished by running it again. Only where two things were taken
away by hand (the snapshot and the `-undone-` directory, or the marker and
the snapshot) can neither side be had: then it lifts the hold, answers
`undo-abandoned-torn` saying what is where, and, as always, raises the dumps
store's next id past every dump a record cites, so no dump takes a cited
id. An undo cut before it moved anything whose snapshot or merge record is
gone or damaged is **dropped**, saying so and why, by whatever finds it
(which writes nothing that time and says to run it again): the target is as
the merge left it.

**Where a merge stands.** `cauldron merge --status <MG-n> --into <target>
--env <env>` reads, and writes nothing: `planned` (cut short before its
journal; nothing landed), `landing` (cut short after it: `recover` settles
it), `abandoned`, `restored`, `merged` (with its undo command), `undoing`
(an undo cut short, which step, and which store is still held),
`undone`, `torn` (a record whose merge the stores do not hold whole) or
`partial` (what an abandoned merge left, its journal gone). Each answer is
read from the stores, judged against what that merge carried (records
only, dumps only, or both: a merge that carried only dumps, the usual
second merge between two cauldrons, wrote nothing to the soup and needs
nothing there), not from a marker: `stores` says what it carried
(`carried`), whether the soup holds the writes it made, how many of its
dumps are there, and whether its record is. A cauldron left `torn` (files
taken away by hand mid-undo) is completed by the owner with `cauldron soup
recover --env <env> --cauldron <target> --settle-merge <MG-n>`. A merge
record left over when neither store holds the merge is moved aside, so the
cauldron is exactly as before the merge. Where the stores hold part of the
merge, the answer lists every record that cites a dump that is not there
(`missing_cites`) and says what to do (`repair`): merging the source again
does **not** repair them (those records are already here and are not
carried again). A cite can be re-pointed by hand: copy the note out of the
source (`soup dump-get <id> --raw`), `soup dump` it, then `soup cite <record>
--remove` the missing cite and `--add` the new one. A record a ripple wrote
keeps its dump cite (its review trail is never changed). Once no cite that
can be changed is missing, `--settle-merge` settles the merge as it stands:
its record then names only what the cauldron holds and lists what was lost
(`settled.lost`, the record as it was kept beside it), and `--status` says
`merged` again. `cauldron status` lists every merge or undo into a cauldron of the
environment that was cut short, with the command that finishes it
(`merges_cut_short` in `--json`).

**The change feed.** `soup_changes` reports each of the merge's soup writes
as a change of an existing op (`create`, or `link` for the third), each
carrying `merge: {id, part: main|ripple|links, from: {cauldron_id}, counts:
{<type>: n}, edges}` (and `resync` when `ids` cannot list every record: read
the soup again). Each carried dump is a `dump` entry, as every dump is its
own write. No new `op` value.

### Local inference

New in 0.1.11; from 0.1.17 the prebuilt bundle carries it, and `cauldron
inference models pull` fetches a model for you when you ask. It has run
whole dump ripples and the fixture evaluation on two real models
(Qwen3.6-35B-A3B at Q8_0 and gpt-oss-120b at MXFP4, llama-server build
12110).

The `inference` service runs a language model **on this machine**, with
llama.cpp's `llama-server`, for work where a smaller model is good enough
and nothing should leave the machine: summaries, curation, and turning a
dump into records (the dump ripple on `--resource local_inference`). It is **not** for
writing code that ships or settling a design question. A completion (what
ripples use) offers the model no tools. From this release a thread can also run on
local inference, with Claude Code's tools (reading and editing files, running
commands) run without asking, inside a sandbox that denies by default and
connects only to the model's own port; what it does not stop is in
[Local threads](#local-threads).

**What it needs, and what it never does.** llama.cpp is not bundled:
install it yourself (on macOS, `brew install llama.cpp`), and the service
uses the `llama-server` on `PATH` (looked up again at every load), or the
one named by `llama_server = "/absolute/path"` in
`~/.cauldron/data/<env>/inference/config.toml`. Each time it loads a model
it first checks that binary with `--version` and `--help` (a build number
of at least 6000, and every flag it passes), and refuses a missing or older
one with what to do. That check proves the version and the flags, not where
the binary came from. Nothing is downloaded unless you run `cauldron
inference models pull` and say yes (below): otherwise you place a `.gguf`
model file on this machine yourself. Either way the model runs with
`--offline`.

**From install to a local ripple.** Every step is yours; the installer
installs the `inference` and `ripples` services but pins and starts
neither. On a prebuilt install `cauldron --env prod build <service>`
installs the image the release shipped (no cargo); from source it compiles
it.

```sh
brew install llama.cpp                                              # llama-server, build 6000 or later (tested: 12110)
cauldron inference status --env prod                                # says what is still missing, and how to get it
cauldron --env prod build inference                                 # the service: off unless you start it
cauldron --env prod pin inference <the version label it printed>
cauldron --env prod start inference
cauldron inference models pull qwen --env prod                      # 34.37 GiB, Apache-2.0: shows where it goes, asks first
#   or a file you already have:
#   cauldron inference models add qwen ~/models/Qwen3.6-35B-A3B-Q8_0.gguf --env prod
cauldron --env prod build ripples                                   # then pin and start it the same way
cauldron --env prod pin ripples <the version label it printed>
cauldron --env prod start ripples
cauldron mcp grant kb --env prod --project <dir>                    # yourself, at a terminal (mcp runs from install)
cauldron ripples run DM-3 --env prod --cauldron kb --resource local_inference --model qwen  # a dump ripple, on this machine
cauldron inference status --env prod                                # loaded or not, memory, idle time, pid, crashes
```

`cauldron inference status` lists, under `missing`, each thing still in
the way, with what to do: the service not installed or not started, no
usable `llama-server` (none on `PATH`, or a build older than 6000: install
or upgrade llama.cpp with Homebrew), no registered model (`models pull` or
`models add`), a model whose memory estimate is over the budget, and a
budget larger than the Mac's memory.

**Getting a model: `models pull`.** `cauldron inference models pull <name>
[--yes] --env <env>` fetches one model from a catalogue built into this
release, and nothing else. The catalogue (`cauldron inference models pull
--list`) holds exactly the two models this release was measured with, each
from llama.cpp's own publisher repository on Hugging Face, pinned at a fixed
revision, with its size and sha256:

| name | file | size | licence | registered with |
|---|---|---|---|---|
| `qwen` (`qwen3.6-35b-a3b-q8`) | `ggml-org/Qwen3.6-35B-A3B-GGUF`, `Qwen3.6-35B-A3B-Q8_0.gguf` | 34.37 GiB | Apache-2.0 | context 65,536; about 36 GiB resident; a 64 GB Mac or larger |
| `gpt-oss` (`gpt-oss-120b-mxfp4`) | `ggml-org/gpt-oss-120b-GGUF`, `gpt-oss-120b-MXFP4.gguf` | 59.03 GiB | Apache-2.0 | context 32,768; about 60 GiB resident; a 96 GB Mac or larger |

Before it fetches anything it prints the size, the licence, where the file
goes (`~/.cauldron/models/<id>/`, shared by the root's environments and
never inside a project), the free disk there and the memory estimate
against the budget, and asks you to type `yes` (or takes `--yes`); away
from a terminal and without `--yes` it refuses. That yes is consent to one
download, not an owner act: `owner_acts` and `CAULDRON_OWNER_ACTS` do not
open or close it. It downloads over HTTPS
only, with macOS's own `curl`, from `huggingface.co`, which redirects the
file to its file store `us.aws.cdn.hf.co`; that redirect is the only one
followed, and it says so. Any other host is refused. The bytes go to a
private partial file beside the destination; if the transfer stops (a lost
connection, Ctrl-C), running the same command again resumes it where it
stopped. Nothing is registered until the whole file is there and its size
and sha256 are the catalogue's; then it is renamed into place and
registered as `models add` would. A file whose sha256 is wrong is not
registered and not deleted: it is set aside as `.<file>.mismatch` and the
command says where. The file is never run. At the 3.7 MB/s measured here,
Qwen takes under three hours.

**Registering a model copies nothing.** `cauldron inference models add
<name> <path> [--context <tokens>]` reads the file once for its sha256 (a
line every 4 GiB says how far it has got) and records, in
`data/<env>/inference/models.json` (owner-only), its path, its identity
(the real path with symlinks resolved, device, inode, size, and
modification and change times), its sha256 and a few facts from its
header. The header is read with every size it declares bounded, and a
header outside those bounds is refused, naming the field. Before every
load the file's identity is compared with the one recorded; if any of it
differs, the whole file is read again, and it is loaded only if its sha256
is the one registered, otherwise refused with how to register it again.
Reading a 60 GB file takes about two minutes, so that is not done at every
load unless `verify_every_load = true` is in the settings; `cauldron
inference models verify <name>` does it now. `models remove <name>` forgets
a model and leaves the file where it is.

**On demand, one model at a time.** The installer does not start the
service. Started, it loads nothing until a request names a model; then it
starts one `llama-server` child for it, on 127.0.0.1, on a port chosen at
each load. Its completions answer only a key made for that load
(`llama.key`, owner-only, removed when the child goes; any process of
yours can read it, as it can the service's door key); llama-server's
only `/health` answers without it, and says only that the child is up
(`/v1/models` needs the key too, in build 12110). A model nobody used for
15 minutes is unloaded and its memory is free again (`idle_minutes` in the
settings); `cauldron inference unload` does it now. Asking for another
model unloads the first. A child that crashes is recorded (`status` shows
its exit and the end of its log), and the next load waits 1 s, then 2, 4,
up to 60 s after repeated crashes. Stopping the service stops its child
first. If the service is killed, the guard process that holds the child
stops it within seconds; if the service and the guard are both killed, the
child runs until the service next starts, which stops it.

**The memory budget.** Before loading, the service estimates the memory a
model needs: the file's size, plus the KV cache for its context (layers ×
KV heads × (key + value width) × 2 bytes × context tokens, from the file's
header), plus 2 GiB for llama-server's buffers. Over the budget, 64 GiB
unless `memory_budget_gib` says otherwise, the model is refused, and the
refusal shows that arithmetic. The context is 65,536 tokens unless the
settings' `context` or the model's `--context` say otherwise; a smaller
context needs less memory, and a dump whose prompt does not fit is refused
by name. For example, gpt-oss-120b (a 59 GiB file) is refused at 65,536
tokens (65.53 GiB) and fits registered with `--context 32768` (63.28 GiB).
The estimate errs high: it counts every layer's cache in full, and
Qwen3.6-35B-A3B measured about 36 GiB resident against 41.37 GiB
estimated.

**A ripple, locally.** `cauldron ripples run <DM-n> --resource
local_inference [--model <name>]` (the model, by its own name, defaults to
the only one registered for local inference) sends the same prompt and
schema to that model on local inference, and its answer is held to the same
schema, caps, journal and `unreviewed` marking as any ripple. Both of its
calls use that model on local inference: there is no Opus retry, so nothing leaves the
machine. Local tokens cost no money, and the caps count them all the same:
3 calls per dump is what stops a runaway loop. The journal adds, per call,
the model, its file's sha256, the tokens and tokens per second. The
`ripples`, `mcp` and `inference` services must be running (not `threads`).

**Comparing backends.** `cauldron ripples eval --dumps <dir> --backends
threads,local --out <dir> --env <env> --cauldron <name> [--local-model
<name>] [--repeat <n>]` (`--local-model` names the model for local inference,
by its own name) runs each fixture dump in `<dir>` (each `.txt` or
`.md` file is one dump) on each backend, and **writes nothing to any soup**:
every answer is judged by the `mcp` service's dry run and never landed. Into
the new `--out` directory go, per dump, each run's records and measures
side by side (`side-by-side.md`) and, for all of them, `summary.md`: schema
validity on the first try and after one retry, record count, records that
quote the dump, regions used, duplicate handles, tokens, time and tokens per
second. Which records are better is for you to judge from those files.
The threads runs are your Claude spend. With `threads` in `--backends`,
`--max-calls <n>` (at most 100) is required; the command prints the most
calls and the estimated input tokens first, and sends nothing unless you
add `--yes`. Each threads call is charged before it is sent, in the
evaluations' own ledger (`data/<env>/ripples/eval.jsonl`), with a daily
input-token cap of its own, and never against the cauldron's caps for runs.
A local-only evaluation needs neither flag. The evaluation runs in the
`ripples` service: Ctrl-C stops the command following it, and stopping the
service stops the evaluation. The `--out` directory is made owner-only.

### Local threads

New in 0.1.26. A thread can run on **local inference**: this Mac, not a
Claude account. Local inference is where a thread runs, never a model and
never an account; the model is one registered with the `inference` service
(`qwen`), and the thread runs the real Claude Code CLI, with its tools,
pointed at that service's `llama-server` on 127.0.0.1. A thread has two
settings: where it runs (`resource`: `claude_code` or `local_inference`)
and its model, by its own name (`qwen`, `gpt-oss`, `opus`, `sonnet`). On
the threads daemon's API, `threads/create` takes `settings: {cwd, resource,
model}` and `threads/{id}/update` takes `patch: {resource?, model?}`; MCP
`agents_spawn` takes optional `resource` and `model`, and a child that
names neither takes its parent's pair. With no resource the model decides:
a name registered for local inference runs there, any other is a Claude
Code model, and a name both offer is refused as ambiguous. The fused
spelling `local:qwen` is refused, with a message saying to send
`{"resource":"local_inference","model":"qwen"}`. A thread on local
inference has no account, and pinning one on it is refused. **No Claude
account and no login are needed**. The model's requests go to 127.0.0.1 only, and its
tools run in a sandbox that refused every other host (measured; below).

**What you need.**

- An Apple silicon Mac with the memory the model takes: Qwen3.6-35B-A3B at
  Q8_0 is about 37 GiB resident at a 131,072-token context, so a 64 GB Mac or
  larger; gpt-oss-120b is about 60 GiB at 32,768 tokens, so 96 GB or larger.
- `llama-server` from llama.cpp (`brew install llama.cpp`; build 6000 or
  later, tested with 12110).
- **The `claude` CLI installed** (Claude Code; tested with 2.1.325). It is
  the program a local turn runs; it is not logged in for this.
  `cauldron inference status` says whether it is found and which version it
  is, and lists it under what is missing when it is not.
- A registered model: `cauldron inference models pull qwen` (it shows the
  size and asks first) or `cauldron inference models add <name> <file.gguf>`.
- The `inference` and `threads` services pinned and started.

**From a fresh install to a local thread answering**, prebuilt or from
source, in the `prod` environment:

```sh
brew install llama.cpp                                    # llama-server
# Claude Code installed, so `claude` is on PATH; no login needed for this
cauldron --env prod build inference                       # a release installs its shipped image
cauldron --env prod pin inference <the version it printed>
cauldron --env prod start inference
cauldron inference models pull qwen --env prod            # or: models add qwen ~/models/<file>.gguf --context 131072 --env prod
cauldron inference status --env prod                      # "nothing is missing"
cauldron --env prod start threads                         # if it is not running already
cauldron tui --chat                                       # n, type a name, enter: a new thread
```

In the chat face, `n` opens the new thread's name box, which says where it
will run and on which model: by default Claude Code (sonnet) when an account
is logged in, else local inference (qwen when it is registered); `tab` steps
through Claude Code's models and then local inference's. Type a message and
press enter: the reply is headed `qwen · local inference`, its cost is $0.00,
and the thread's rows carry a `local` tag. The first turn loads the model (about 7 s for Qwen from a warm
disk); later turns reuse it. Press `n` inside a project: outside one, a new
thread runs in the bucket (`~/.aui/miscellaneous`), and a local turn there is
refused, because no local turn may read `~/.aui`; the name box says so
before you press enter.

**Moving a thread between Claude Code and local inference.** In a thread, `o`
opens its sheet. Its "runs on" row chooses Claude Code or local inference
(this Mac), the latter only when models are registered; its "model" row
cycles only that resource's models (Sonnet → Opus → Fable on Claude Code;
qwen, gpt-oss on local inference) as a preview. The change is sent when you
stop pressing (or on esc), saying in one line when it changes where the
thread runs. A model change applies to the
next turn. The two sides do not share a conversation: after a change across
the line the next turn continues that side's own conversation of the thread
if it has one and starts fresh otherwise, and the thread says which. A thread
that passes through local inference returns to the same Claude account and
session. With no Claude account at all, a Claude model is refused when you
create the thread, naming local inference's models; with neither an account nor a
model, it says what to do.

**What local inference's models are good for, measured.** Twenty small file tasks (read
a line, edit a value, write a script, rename a function, fix a bug and run
it, grep, edit JSON…), one fresh session each, with Claude Code 2.1.325
against llama-server build 12110. These were measured on an earlier build of
local threads and not re-run on this release:

| model | tasks right | malformed tool calls | median time per task | context |
|---|---|---|---|---|
| Qwen3.6-35B-A3B, Q8_0 | 19 of 20 | 0 of 41 | 5.0 s | 131,072 |
| gpt-oss-120b, MXFP4 | 15 of 20 | 0 of 36 | 19.8 s | 32,768 |

Qwen is the default model on local inference. gpt-oss's calls were well formed, but it
copied Read's line-number prefixes into edits and reported success on edits
that had failed, and its 32k window fills in a few dozen tool calls. Use a
local thread for summaries, curation, triage, bulk reading and first-draft
design reading: **not for code that ships**. One request runs at a time on
the server; a second local thread waits its turn.

**What a local turn can reach, and what it cannot.** The model's text goes
only to `llama-server` on 127.0.0.1, and so do the `claude` CLI's own
requests: the endpoint and a key made for that load are pinned in a private
settings file, the CLI's config directory is a dedicated empty one (no
login), every credential, provider and proxy variable is removed, and
non-essential traffic is off. A repository's `.claude` settings, hooks,
`apiKeyHelper` and `.mcp.json` are not loaded, and the endpoint is checked to
be loopback when it is handed over and again at launch.

**The model's tools run commands in the project without asking you**, as
they do on Claude threads: Read, Edit, Bash and the rest run under the
CLI's skip-permissions mode, with your user's access to the thread's working
directory. A file in the project can tell the model to run something, and it
may. To have tools refused instead, set a permission mode: in the terminal
interface, Settings › Permissions (applied to each thread started from its
Threads tab, when it starts; the thread's first line names the mode the
daemon applies), or a thread's `permission_mode` on `threads/create` or
`threads/<id>/update` on the daemon's API. A local turn has nobody to
approve a tool, so a tool that would ask is refused. Measured on six small
tasks: with no `permission_mode` 6 passed; `acceptEdits` 3 (every shell
command was refused); `default` 2 (edits and most shell commands refused);
`dontAsk` 2 (Edit, Write and Bash refused, and one Read; one of the two
passed by working the answer out without running the script).

What bounds a command the model runs is the macOS sandbox every local turn
runs in (`sandbox-exec`). Its profile denies everything by default and
allows a short list, each entry for a stated reason
(`services/threads/src/local_sandbox.rs`; `threads local-sandbox-profile
<dir>` prints the profile a turn in `<dir>` gets). Measured on the release
build, from inside a turn and with the same profile under `sandbox-exec`:

- **network**: one outbound connection is allowed, to the leased
  `llama-server`'s port. Every other port on this Mac (the threads daemon,
  the supervisor, every cauldron service, a listener of the test's own),
  every other host, name lookups, UDP, unix sockets (an `ssh-agent`, a
  `tmux` server, a stand-in for docker's) and listening on a port were
  refused;
- **starting programs outside the sandbox**: `open` (of an app the command
  built in its directory, and `open -a Terminal`), `osascript`,
  `launchctl` (`submit`, `bootstrap`, `asuser`), a job submitted to launchd
  by a program the command compiled (launchd answered "Operation not
  permitted"), `at`, `crontab`, `sudo` and other setuid programs, and
  `sandbox-exec` itself were refused; so were the system services behind
  them (LaunchServices, Apple Events, the security server, the pasteboard,
  preferences, name lookup and the rest: only user and group lookups,
  notifications and logging are allowed);
- **reading**: the system, developer tools and the toolchains under your
  home directory (`~/.cargo`, `~/.rustup`, `~/.nvm`, `~/.pyenv`,
  `~/.gitconfig` and the like, listed in the source; add more with
  `sandbox_read` in `local.toml`), the `claude` program, and the turn's
  three directories below. The rest of your home directory was refused,
  and these are refused even inside an allowed directory or a working
  directory that contains them: the cauldron root and its data (every key,
  the seam table, every service's store, `local.toml`, `config.toml`,
  `env.toml`), other threads' config directories, `~/.ssh`, `~/.gnupg`,
  `~/.aws` and the other cloud tools' directories, `~/.config/gh`,
  `~/.netrc`, `~/.npmrc`, `~/.claude` and `~/.claude.json`, keychains and
  browser profiles. A file's existence and size (`stat`) can still be read
  outside those;
- **writing**: only the thread's working directory, a temporary directory
  made for the turn and removed after it, and the thread's own CLI config
  directory. Anywhere in those three (so nothing can be built in the
  temporary or config directory and moved into the project), files that
  something else runs later with more power are refused: `.claude/` (settings, hooks, commands,
  agents, skills), `CLAUDE.md`, `AGENTS.md`, `.mcp.json`, everything in a
  `.git` except what git writes in ordinary work (so `commondir`, `info/`,
  config, hooks, worktrees and alternates cannot point git at a payload, and
  no rebase state, whose todo can hold a command: `git rebase` and `git am`
  fail in a local turn; commit, branch, merge, stash, a single cherry-pick
  and gc work), and any new `.git` (so `git init`, `git clone`,
  `git config` and `git worktree add` fail in a local turn), `.husky/`,
  `.githooks/`, `.pre-commit-config.yaml`, `.envrc`, `.vscode/`, `.idea/`,
  `.zed/`, `.devcontainer/`, `.cargo/config.toml`, `.npmrc` and
  `.yarnrc`. Inside the config directory, its settings and every file the
  CLI would load as instructions or MCP servers are refused, and the daemon rewrites the
  settings before each turn;
- **what it leaves behind**: every process a turn starts carries marks
  only its sandbox has (the turn's and the thread's). When the turn ends,
  is cancelled, the thread next launches, or the daemon stops or starts,
  each process with the mark is first frozen and then killed, so a storm of
  processes that fork and exit cannot outrun it: a `nohup`, a double fork
  and a `setsid` child were gone within a second, and 600 fork storms (300 with the sweep slowed on purpose between listing and looking) were all contained. If anything survives, the daemon touches none of the thread's
  files and refuses its next turn until nothing of it is alive. If the
  daemon is killed outright the processes keep running until it next
  starts, or the thread next launches, which kills them.
  Background tasks are off for local turns. If `sandbox-exec` is missing,
  the profile does not load, or the kill cannot be proved to work, the turn
  is refused and nothing runs.

A local thread whose working directory is `/`, your home directory or a
directory above it, a directory inside cauldron's own files, a toolchain
directory (`~/.cargo/bin` and the like), `~/Library`, `~/.config` or
`~/.local`, or one that contains cauldron's files or your credentials, is
refused with the reason, and so is one at, in or above a directory the
install loads service or MCP declarations or builds from (a source
checkout, a declared build workspace), and one at, in, above or below any
cauldron checkout, known to the install or not. A turn cannot rename or replace its working
directory or its config directory, and the daemon checks before every turn
that both are the directories the thread had (a swapped one refuses the
turn); it never follows a link a turn left in its config directory, and
keeps the turn's settings file (with the model's key) out of every place a
turn can write.

**What the sandbox does not stop.** A command can change any ordinary file
in the thread's working directory: source code, tests, a `Makefile`, a
`package.json` script. Whatever you, a Claude thread (which is not
sandboxed) or your editor later runs from that directory runs with your
full access, so review what a thread on local inference changed before you run it. A
git directory that already exists there under another name than `.git` (a
bare repository, a test fixture) is ordinary files to the sandbox too. The
list of refused files above cannot be complete. A command can also use the
CPU, the memory and the disk while its turn lasts, and it can list the
processes running on this Mac and read their command lines (not their
environments): the sandbox cannot refuse that (measured). Cauldron puts no
key on a command line, and nothing a turn reads can leave the Mac. A tool that needs the
network for its work (`cargo` fetching a new crate, `npm install`, `pip
install`) fails; crates already in `~/.cargo/registry` build with
`--offline`.

Outside a `.git`, a turn cannot write the files that make git take a
directory for a repository (`HEAD`, `commondir`, `gitdir`), so a `git
status` in a directory a turn wrote runs nothing it planted. A Claude turn
in a directory a local turn ran in (or one inside or above it) loads no
project settings, hooks, project MCP servers or `CLAUDE.md` (with its
imports), and no plugin directory there, and says so on the thread, until
you review the changes and run `cauldron local-threads --reviewed <dir>`
(refused while any local turn has not been shown to be over, or a
process of one is running);
the `claude` program it runs is never one found through a relative `PATH`
entry or one inside the directory. Such a Claude turn can still read text
the local turn wrote, and runs the local turn's code if you ask it to
build, test or run anything there. The terminal interface drops every
control character and bidirectional override from what it draws, whatever
the text's source, so a reply cannot write your clipboard, retitle the
window or redraw the screen, and its open key refuses a file macOS would
run when opened (`.app`, `.command`, `.terminal`, `.fileloc`, …).

The first time a local thread is created in a directory (or a thread there
moves to local inference), the thread says so, as a warning in the terminal
interface; `cauldron local-threads` says it too:

> A thread on local inference runs commands confined to this directory that cannot reach the network or your private files, but files it changes here (build scripts, Makefiles, package scripts) run with your full access if you later run them: review its changes before running them in a project you do not trust.

In 22 small tasks through the daemon on Qwen3.6-35B-A3B (reading and
editing files, `git status`, `diff`, `commit` and a branch, Python and
Node scripts, `cargo build`, `make`, `cc`, a failing unit test fixed),
21 passed under this sandbox, in each of two runs on release builds.
The misses: `cargo build` with no `cargo` on the daemon's `PATH` (with it
there, three of three), and once a task where the CLI exited after a
ToolSearch call with no refusal (three of three on rerun).

Behind the sandbox, the threads daemon's door is closed to any program that
does not hold its key (`data/<env>/threads/door.secret`, 0600, made at its
first start), and refuses web pages outright. A client proves it holds the
key without sending it, and the daemon proves it back before the client
sends anything, so a program that takes the daemon's port learns nothing
(`services/threads/docs/door-key.md`). With no Claude account, nothing a
local thread does reaches a cloud provider. The cost is $0 and
nothing counts against any account. If the inference service is not
running, has no such model, or refuses, the turn fails at once with the
command that fixes it; it is **never** sent to a Claude account instead.

A Claude thread runs its tools without asking and without this sandbox:
it can read the door key like any program you run, and its `/mcp` door lets
the model start and message threads by design.

**Where the model comes from.** The `inference` service owns `llama-server`:
one model at a time, its memory budget and idle unload. A local turn leases
the model from it for the length of the turn, so the model is never unloaded
or swapped under a running turn; a turn for another model waits until the
first is released. `cauldron inference status` lists the leases. The
optional settings are in `local.toml` beside the threads daemon's config
(`services/threads/docs/local-inference.md`).

**Before going back to an older `threads`.** No published release runs a
thread on local inference: 0.1.25 and every release before it lack local
support. This release stores such a thread so that each of them (checked
against the published 0.1.19 to 0.1.25) refuses its messages and starts
nothing: the thread is still listed, and sending to it answers ``json:
unknown variant `local_inference`, expected `auto` or `named` ``. A thread
on local inference written by an earlier build of this release is stored
that way when this release's daemon next starts. Even so, so that nothing
is left unusable, `cauldron pin threads <older>` and `cauldron rollback threads` refuse
while any thread runs on local inference, and the supervisor's automatic
rollback moves them back to their Claude models first when an account
exists, and otherwise does not roll back (it parks the service, which
strands nothing, and logs what to run). The rollback, by hand:

```sh
cauldron --env prod local-threads               # lists them: resource=local_inference  model=qwen  returns-to=...
cauldron --env prod local-threads --resource claude_code   # moves each back to Claude Code, its Claude model and account
                                                #   (alias --backend claude_code; --to-claude still works;
                                                #   this release's threads running, a Claude account logged in)
cauldron --env prod local-threads               # must say no thread runs on local inference
cauldron --env prod pin threads <older version>
```

With no Claude account there is nothing to move them to: delete the local
threads, or stay on this release.

**No published `threads` has a door key.** The door key is new in
0.1.26: every published threads, 0.1.25 and each one
before it, opens the daemon's door with no key at all, so going back to any
of them reopens an unauthenticated threads door to every program running as
you. So once a threads of this release has run in an environment (its door
key, `data/<env>/threads/door.secret`, is there), this release's cauldron
refuses to launch an older threads build there, however it was chosen:
`pin`, `rollback`, the automatic rollback, or a hand edit of `version = …`
in `data/<env>/env.toml` followed by `cauldron start` or `cauldron
restart`, and every launch by this release's daemon holding the
environment. A refused restart
leaves the running threads up; under the daemon a refused launch parks
the service, says why in `cauldron status` and its log, and is not
retried. It is refused the same way while any thread is on a local
model. To launch the older build anyway, ask for it by name: add
`--allow-downgrade` to the `pin`, `rollback`, `start` or `restart`. That
writes `data/<env>/allow-downgrade.threads` (one line, the version it
allows; you can write it by hand), which the holding daemon honours for
its own launches and restarts of that version. Every launch it allows is
logged, on the daemon's log and in the `launch` record of
`data/<env>/supervisions.jsonl`, and the file is removed by the next
launch of a threads build with local support.

A rollback to such a build is the whole bundle, not `threads` alone, and
the refusal above does not stop it: after installing an older bundle, the
daemon holding the environment is the older one, which knows no door key
and launches its own keyless threads, every time, even where
`door.secret` exists. That threads serves any program on this Mac (as
published 0.1.25 does), and this release's clients refuse a daemon that
needs no key (a program on the port could claim that to receive their
prompts).

## Known limitations

This is an early release. These are known:

- **macOS only.**
- **A merge is a copy, of one size.** `cauldron merge` does not change a
  record it does not carry (an edge a record already in the target gained
  in the source since is listed, not added), a dump removed in one cauldron
  afterwards is not removed from the other, and `--undo` is refused once
  anything but the merge has written to the target; undoing a merge while
  keeping later writes is not offered (a later write can name the merge's
  records, and writing it again would make it another write). A source
  over 20,000 records, or estimated to take longer than that many would,
  needs `--allow-large`, and one around 100,000 records takes about a
  quarter of an hour with the target refusing writes. A source whose write
  would pass the soup's per-statement fuel (dense edges, mostly) is refused
  whatever the flag: it cannot land as one statement. A
  `cauldron` older than merging (0.1.17 and before) lists a merged record a
  ripple wrote that nobody decided as unreviewed, but a carried approval or
  rejection reads to it as an ordinary record (it does not count it as
  decided in its queue), and it cannot finish a merge or an undo that was
  cut short: it is refused while the merge or the undo holds the target,
  until this release settles it.
- **Nothing acts on a dump by itself unless you turn it on.** Curate a dump
  into records with `/cauldron:curate-dump`, run the dump ripple on it by
  hand (`cauldron ripples run`, see [Ripples, by hand](#ripples-by-hand)),
  or turn automatic processing on for a cauldron (`cauldron ripples on`,
  see [Ripples on their own](#ripples-on-their-own)). It is turned on for
  one cauldron, never for a name: removing, renaming or making a cauldron
  again under the name never carries it over.
- **The secret scrubber is not a guarantee.** It replaces known credential
  formats and long random strings in what a ripple sends and writes, and
  misses secrets in other shapes: do not run a ripple on a dump you know
  holds one (remove the dump instead). threads keeps the prompt of every
  ripple call (scrubbed) in its own store until you delete it. A dump
  longer than one call's input cap is not processed.
- **Automatic processing is tested with stand-ins only.** Its runs, kills,
  retries and caps are tested against a scripted backend, and its parks,
  fast failures and token counts against a fake threads service, with the
  real `mcp` door; no automatic run has been made against a real model or
  a real threads.
- **After a downgrade to 0.1.9, ripple records are not marked.** 0.1.9 reads
  a 0.1.10 store, but shows records a ripple wrote without `unreviewed`.
- **An older release ignores region locks.** A 0.1.13 command line or
  `mcp` service reads and writes a store with region locks as before, and
  its writes are not held back by them; a ripple's head-revision check
  still catches a boundary such a write changed, but not a record it added
  to a held region. Upgrade the `mcp` service with the command line: a
  0.1.14 ripples service refuses to write through a 0.1.13 one.
- **Which regions a ripple holds while it thinks is a scored word match**
  between the dump and the regions' handles and boundaries, not a reading
  of what the dump means; it has not been measured on real dumps. A dump
  it matches to no region holds nothing during its call, and its records
  are held only for the write itself.
- **A ripple writes no cluster and no claim.** Clusters and claims are
  written by you or a session (`cauldron soup import | claim`, `soup_put`,
  `soup_claim`); a ripple's batch holding one is refused, by name.
- **The terminal interface shows a soup's clusters read-only.** Its
  Cauldron tab lists them under `Soups, read-only`, apart from its own
  clusters, and makes no cluster there (see "The terminal interface's
  Cauldron tab" above).
- **An older release does not see clusters.** A 0.1.14 or 0.1.15 command
  line or `mcp` service reads and writes a store that has them, and leaves
  them out of its ordinary reads; its `soup_changes` lists their writes by id (a claim
  or a release as `update`). Asked for the pool by name, that command
  line reads clusters raw (`--pool cauldron`) and lands a cluster record
  with its claims (`soup import --pool cauldron`), judged by the pool's own
  pinned grammar, so that write is checked as this release checks it. A
  cluster record sent to a 0.1.14 or 0.1.15 `mcp` service (a `soup_put`, or
  an import it lands) is refused as an unknown type: upgrade the service with the
  command line.
- **A claim stays on the region it names.** Superseding a region does not
  move its claims: the claim stays on the retired region, the region that
  replaces it lists no clusters until they claim it, and a cluster may still
  claim the retired one. Release and claim again (`soup_claim`) to move a
  claim. Moving claims on a supersede would make every supersede a write to
  the cluster pool as well; this release leaves the two apart.
- **A cluster cannot be changed or retired.** `cauldron@1` has no
  `supersedes`, no state and no removal: a wrong handle or boundary stays.
  Write a new cluster and move the claims to it.
- **Selecting text in the terminal UI** (from 0.1.18): drag over any text
  in the cauldron face (a modal, an error, a list, a page, a setting) and
  release to send it to the terminal's clipboard (OSC 52). A drag never
  activates or changes what it starts on; a press acts only as a click
  (released where it was pressed). OSC 52 is not acknowledged, so the face
  cannot know whether the copy landed, and says so: Terminal.app does not
  accept OSC 52 (turn off View > Allow Mouse Reporting, Cmd-R, or hold Fn
  while dragging to use its own selection); iTerm2 accepts it only with
  Settings > General > Selection > "Applications in terminal may access
  clipboard" on (else hold Option while dragging); most other terminals
  accept it, and Shift held while dragging gives their own selection.
- **Going back from 0.1.18.** `cauldron --env <env> rollback threads` and
  `rollback mcp` re-pin the builds that ran before the upgrade (the
  installer's closing lines print both). Running an older release's
  installer instead moves only `mcp` back. Rename any account named by an
  address to an `[A-Za-z0-9_-]` name before going back to 0.1.17, which
  refuses address names.
- **Tests that touch the real keychain are opt-in.** The account-script
  suites `claude-accounts-prune`, `claude-accounts` and
  `add-account-login` (conformance), `prove-accounts.sh` (which also runs
  a real Claude turn per account), and the codesigning-identity tests read
  or write your login keychain; each refuses to run unless
  `CAULDRON_TEST_ALLOW_REAL_KEYCHAIN=1` is set. A threads daemon a test
  starts never runs the real `security`.
- **The prebuilt binaries are for Apple silicon only, and are not
  notarised.** They are ad-hoc signed (see [Install](#install)). On an Intel
  Mac, build from source. The prebuilt `threads` keeps the bundle's ad-hoc
  signature: `HARNESS_SIGN_SCRIPT` is not used on that path.
- **The account helper scripts are installed with cauldron (from 0.1.17).**
  `add-account`, `claude-accounts` and `claude-login-browser` ship in the
  bundle and are laid down by `scripts/install` (prebuilt or from source;
  an upgrade with `--replace-running` replaces them) at
  `<root>/share/cauldron/scripts/threads/`, every directory and script
  0755 and yours. Logging an account in from the terminal UI (the terminal UI
  runs `add-account`), rotation (`claude-accounts rotate`) and the
  account board's "make this the machine's login" action (`tui pool`, key
  `s`, which runs `claude-accounts set-live-login`) use that copy, which runs
  the installed `threads`, never `cargo`, against the environment's threads
  store. The daemon and the terminal UI run a helper only from an absolute
  path to a regular file you own that group and others cannot write, in
  directories owned by you or root that nobody else can write; anything else
  is refused, and a missing one is refused naming the install that lays it
  down. `TUI_POOL_ACCOUNTS_TOOL` still names another copy, checked the same
  way. Run by hand, an installed copy needs the store named
  (`CLAUDE_ACCOUNTS_HOME=<root>/data/<env>/threads/store`). From 0.1.18 the
  scripts run on macOS's own `/bin/bash` (3.2); no second bash is needed
  (issue #33). A new account is named by its email address (the terminal
  UI asks for it) and shown by it in full; an older account keeps its
  name, and can take its address with `threads accounts rename <old>
  <address>`, which is refused unless the slot's login records that very
  address (its login hint or the account in its `.claude.json`), and
  refused when it records none: log the slot in again under its current
  name first (issue #35). An address-named account logs in only as that
  address. From
  0.1.21 a login from the terminal UI runs in the terminal UI's
  own session (issue #30): the threads daemon prepares it (the snapshot
  that lets a wrong-account login be undone), the terminal UI runs
  `add-account --login <address> --no-browser`, shows the sign-in address
  and passes the code you paste only to the script, and the daemon then
  checks with the server which account the slot signs in as, putting the
  slot back if it is another. One login per account runs at a time, every
  wait ends inside the daemon's 15-minute hold, and a login reported late
  is still checked. Upgrade the terminal UI and the daemon together: each
  refuses the other's older login at once (see CHANGELOG.md). **A login
  from a prebuilt install has still not been confirmed with a real
  account by the project**: the paths are tested against stand-in
  scripts, a stand-in `claude` and a fake keychain only.
- **A dump is removed from a shell only.** `cauldron soup dump-remove
  <DM-n> --env <env> --cauldron <cauldron> --yes` erases one dump's content
  from the cauldron's directory and leaves a tombstone; it is refused while
  the `mcp` service holds the dumps store (revoke or stop it first). The
  plugin's README has the details.
- **Claude Code is the only remote inference provider that runs.** Config
  shows the other token sources, endpoints and templates greyed out, and
  refuses to act on them. The one local provider is llama.cpp's
  `llama-server`, through the `inference` service.
- **Local inference runs the dump ripple and local threads.** Whole ripples
  and the fixture evaluation have run on two real models; a thread can run
  on local inference (see [Local threads](#local-threads)). A local run never falls back to Claude,
  and the evaluation reads fixture dumps from text files and does not
  measure recall or memory use. `models pull` offers only the two measured
  models, which need a Mac with 64 GB of memory or more. See [Local
  inference](#local-inference).
- **A local thread's tools run without asking, inside its sandbox.** They
  can change any ordinary file in the thread's working directory (code, a
  `Makefile`, a `package.json` script), and whatever later runs those
  outside the sandbox runs with your access: review the changes of a thread on
  local inference before running them. A local turn cannot `git init`, `git clone`, `git
  config` or install packages from the network. See [Local
  threads](#local-threads) for what the sandbox refused, measured.
- **Parts of the UI read sample files, not the daemon.** These are the Status
  Mesh, Soup and Bus views and some Config views. The Threads tab, Status →
  Tokens and the threads face (`cauldron tui --chat`) are wired to the live
  threads daemon, and the Ledger reads the environment's own data.
- **Stopping a turn stops its process group, not every descendant.** Each
  turn's `claude` is started as the leader of its own process group. When
  the threads daemon stops a turn (you cancel it, a budget or usage limit
  stops it, its output stalls), it sends the whole group SIGTERM and,
  after a grace window (3 seconds; `THREADS_KILL_GRACE_MS`, in
  milliseconds), SIGKILL. That reaches the shells, tools and MCP helpers
  `claude` started. A descendant that leaves the group, by calling `setsid`
  or daemonising itself, is not reached and keeps running; no test covers
  that case. `THREADS_TEARDOWN=child_only` signals `claude` alone and is
  kept only as a comparison.
- **Cluster seeding runs a local stand-in.** The model-backed seeding call needs
  a `type-one` tool that this release does not include. Without it, cauldron
  seeds a new cluster by matching words between your boundary and the
  environment's contents, and labels the result `stand-in`.
- **The Ledger is drawn as a tree** rather than as fork-and-join rails.
- **Re-logging into a disabled Claude account does not re-enable it**, and the
  account pool can show a usage reading that is out of date. (A fix is
  planned.)
- **A large threads write-ahead log can slow the daemon's start.** A log left
  from earlier runs is folded only every five minutes, so a big one can stall
  startup. (A fix is planned.)

## Roadmap and changes

[ROADMAP.md](ROADMAP.md) lists what comes next, and [CHANGELOG.md](CHANGELOG.md)
lists what each release contains. Not baked yet, and on the roadmap: Codex
and other inference adapters, local inference for more than the dump ripple
and the evaluation, encrypted cauldrons (fully
private, never leaving your machine), remote cauldrons, and meshes of them.

## License

Licensed under the [Apache License, Version 2.0](LICENSE). See [NOTICE](NOTICE).

# Roadmap

This is a plan, not a promise: items can move, and this file changes as they
do. Nothing below has a date. What each release actually contains is
recorded in [CHANGELOG.md](CHANGELOG.md).

## Shipped

- **0.1.2 and 0.1.3: the V1 interface.** Two tab bars, a first-run screen,
  the Ledger's first version, the account pool and its usage, secret human
  actions, `cauldron ctl`, and account polish.
- **0.1.4 and 0.1.5: a soup as a knowledge graph from Claude Code.** The
  published soup schema, `cauldron create` and `list`, the `cauldron soup`
  verbs, `cauldron link`, and the Claude Code plugin with its curator.
- **0.1.6: the MCP door**, a supervised service through which Claude Code
  sessions read, search and write the cauldrons their owner grants.
- **0.1.7: dumps**, raw text or a session transcript kept in a cauldron.
- **0.1.8: from install to a working session**, curating a dump into
  records by hand, `cauldron rename` and `remove`, a cauldron's data private
  to its owner.
- **0.1.9: removing a dump for good**, the MCP service hardened, and a
  schema for `--remint` batches (issue #17).
- **0.1.10: the first ripple, run by hand**: one dump into unreviewed
  records.
- **0.1.11: local inference**: the dump ripple run on local inference, on this machine.
- **0.1.12: automatic ripples behind a setting**, off by default and turned
  on per cauldron by its owner at a terminal, with a secret scrubber.
- **0.1.13: the review queue**: the records a ripple wrote, grouped by dump,
  approved or rejected in bulk by the owner at a terminal.
- **0.1.14: region locks**: a ripple locks by region, never the whole
  soup: from before its model call until its records land it holds the few
  regions its dump clearly points at (often none), and it takes the regions
  its records go into for the write itself, so a write elsewhere in the
  soup lands meanwhile, a write into a held region is refused at once by
  name with a retry-after, and a region whose boundary changed under the
  ripple makes it plan again once, told what changed.
- **0.1.15: cauldron on an Apple silicon Mac without a Rust toolchain**:
  prebuilt, ad-hoc-signed arm64 binaries with checksums and an installer
  path that uses them (issue #22), a plugin MCP launcher that does not
  depend on Claude Code's `PATH`, and `cauldron soup import-corpus`, which
  brings records in the older corpus format into a cauldron's soup (issue
  #4).
- **0.1.16: clusters claiming regions** (issue #1): a cluster, an area of
  the surface with a name and a boundary, claims the regions of a soup it
  covers, in a second published schema (`cauldron@1`) beside the unchanged
  `workspace@6`; `soup_claim` and `cauldron soup claim`; a region lists the
  clusters that claim it; `import-corpus` brings an older corpus's clusters
  in with their claims; and `soup_changes` can wait for the next change
  (`wait_secs`), the polling half of issue #7.
- **0.1.17: the consumer interface as written** (issue #1): every tool in
  the interface table of issue #10 answers when called as the table writes
  it, a Claude Code project can have a server for one cauldron, who may act
  for the owner becomes the owner's setting (issue #25), and the prebuilt
  bundle carries local inference and the account helper scripts (issue
  #30).
- **0.1.18: installing and upgrading from a prebuilt bundle** (issues #30
  to #35): `install --replace-running` moves the threads daemon to the new
  build as it does the MCP service, so the account helpers it lays down
  are the ones the running daemon reads; account login runs on macOS's own
  bash and reports where it stalled; an account is named by its email
  address; and text can be selected and copied on every surface of the
  terminal interface.
- **0.1.19: merging cauldrons** (issue #9): `cauldron merge <source> --into
  <target>`, a copy of one cauldron's soup and dumps into another, all or
  nothing, with the plan printed first, ids re-minted, look-alike regions
  kept and flagged, nothing carried twice (so a source merged again brings
  only what it gained), each decision carried only as far as the source's
  own history records it (carrying decisions is the owner act `merge`), a
  default ceiling of 20,000 records or the time they take (`--allow-large`
  above it; a source past the soup's per-statement fuel is refused), and a
  resumable `--undo` that never removes a write the merge did not make,
  with `soup recover --abandon-undo` when it cannot be finished.
  Not yet: a merge that changes a record it does not carry (an edge a
  record already in the target gained since is listed, not added), an
  undo that keeps later writes, and a merge in more than one write (so a
  very large or edge-dense source neither holds the target for minutes nor
  is refused).
- **0.1.20: user-defined grammars** (issue #28): a cauldron holds grammars
  (ontologies) you write beside `workspace@6` and `cauldron@1`, each a
  `kind@version` in a pool of its own, registered with `cauldron soup
  grammar add` (the owner act `grammar`); their records are written and
  read through the same verbs and MCP tools as any record, edges reach the
  workspace and other user grammars, and the spine records every user pool
  and checks each pool file against it at every open (`rebind` takes back
  an older copy, `remove` an empty grammar); `soup get --edges-in` says what
  points at a record. Not yet: a new version of a registered grammar,
  removing one that holds records, region membership and ripples for user
  records, publishing a user grammar (`soup_grammar`, `grammar export`),
  and merging user pools (a merge whose source holds user records is
  refused).
- **0.1.21: history, a summary, and the login in the interface** (issues
  #7, #11, #30, #10): `soup_changes` reads the kept history from `start`
  and, with `detail`, names each write's writer and deltas; a read-only
  Summary tab shows where each cauldron stands; the terminal interface
  runs the account login in your own session while the threads daemon
  checks the account it signs in as; `soup_put` lands while the `mcp`
  service is stopped; the threads daemon holds a large store; and the test
  suites never reach your keychain.
- **0.1.22: the interface release** (issue #29): a cauldron's Threads tab
  lists that cauldron's own threads, a page at a time from the threads
  daemon's `threads/cauldron-list`, with an Unassigned band for the rest,
  and starts new threads there on the Claude accounts, with their model
  (no release before 0.1.26 runs a thread on local inference); one tab bar, the settings pages under Settings, permissions
  global with a per-cauldron override; the Cauldron tab shows the
  environment's soups read-only; and the daemon catches a slow interface up
  with only the rows it missed, so a burst no longer stalls it.
- **0.1.23: the installer compares versions**: an install names itself a
  fresh install, an upgrade, a reinstall or a downgrade, counting every
  environment's binary and pins; a downgrade, or an installed build it
  cannot name, is refused unless `--allow-downgrade` is given, and the dry
  run gives the same answer.
- **0.1.24: versions for a user grammar** (issue #28): a registered
  grammar takes a next version that adds names freely and renames or
  retires them only through an explicit mapping; no record is rewritten,
  older records stay readable, a retired name stays reserved, and merge and
  undo work across versions. The first second version moves that soup's
  spine to schema 2 for good, so 0.1.23 and earlier can no longer write to
  it; `grammar add` says so and asks first.
- **0.1.25: notes for issues #13 and #26**: what stopping a turn stops (its
  process group, not a descendant that left it), and how to find and reject
  the records drawn from a removed dump; two corrections of earlier notes
  (a merged copy's `schema_version` is its source's; no release runs a
  thread on local inference).
- **0.1.26: threads on local inference**: a thread runs on this Mac, on a
  model the `inference` service registered, with no Claude account; where
  it runs (its resource) and its model are two settings, chosen in the
  Threads tab's new-thread box and the chat face. The threads daemon
  leases the loaded model from the `inference` service for each turn, so
  one memory budget covers both, and a local turn runs the Claude Code CLI
  in a deny-by-default sandbox that reaches only the model's port. The
  threads daemon's door needs a key, proved and never sent. Going back to
  an older release leaves local threads refused there, never run on Claude.
- **0.1.27: a held door key is proved on an open door**: an interface
  holding the threads daemon's door key connects to a daemon that still
  serves clients without the key but offers the challenge, proving the key
  without sending it and checking the daemon's proof before any request; a
  daemon that offers no challenge, or cannot prove the key, is refused.

## Next

- **Ripples on by default in a fresh install**, once the conditions hold:
  enough real dumps processed and reviewed with a reject rate the owner
  accepts, tokens per dump measured with no cap ever passed silently, the
  scrubber's corpus with no known-format miss, every kill and restart
  proven to land once, and `ripples off` documented and reversible. An
  upgrade would still leave it off.

## Open issues, not yet scheduled

- **Changes as events** (issue #7): a streaming subscription to what
  changed in a soup (a soup shape to subscribe to). `soup_changes` can
  already wait for the next change, and from 0.1.21 it reads
  the kept history of which write changed what (`start`, `detail`).
- **Ripples proposing clusters and claims**: a ripple writes neither today.
- **Ripples that split writing from reasoning** (issue #27): cheaper models
  write to the graph, and a stronger one reasons over issues,
  contradictions and work items to harmonize them. Until then a ripple's
  first call is Opus.
- **A summary page in the face** (issue #11): a first, read-only Summary
  tab is in 0.1.21. What it covers, whether it is where the face opens, and
  a headless form of it are for the owner to decide; it follows the soup by
  a 2-second poll until the soup shape above exists.
- **Comparisons with two other tools**, as input for design: octomind's
  cross-session learning (issue #12) and Prospero's headless harness
  (issue #13).
- **Notarised binaries**, signed with a developer identity, so a browser
  download runs without removing the quarantine attribute.

## 0.2.0

Ripples and the soup engine: dumps set off ripples of every kind, the soup
engine is hardened, and the Ledger shows real ripple events. The 0.1.x
releases carry only the dump ripple.

## Further out

- **Inference adapters** on the threads daemon: Codex first, then others.
- **Local inference** for the rest of cauldron's model work (0.1.11 runs
  the dump ripple and its evaluation on it, and threads from 0.1.26).
- **Encrypted cauldrons**: local inference only, everything encrypted at
  rest.
- **Cloud and remote cauldrons**, and **mesh setups** of several machines.

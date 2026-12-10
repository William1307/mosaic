# patches/

Our changes to code in `vendor/`. `vendor/` itself is never edited (enforced in `.claude/settings.json`).

- One patch per concern: `vibepollo/0001-fixed-canvas-size.patch`, numbered in apply order.
- Make a patch: work in a throwaway clone of the upstream repo, commit, then
  `git format-patch -1 --stdout > patches/vibepollo/0001-....patch`.
- Apply (on the build machine): `git -C vendor/vibepollo am ../../patches/vibepollo/*.patch`.
- Each patch starts with a commit message saying why, and which upstream version it was made against.
- Before adding one, ask: can the agent or client do this instead? Every patch is a rebase cost.

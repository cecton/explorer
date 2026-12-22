---
title: GC roots of a flake devshell
summary: The devshell profile and flake input roots kept in the per-repository directory, what nix keeps alive on its own while a session runs, and what the roots add.
refs: src/environment.rs, src/session_daemon/daemon.rs, root_flake_inputs, input_roots, Source
---

**While a session runs** nothing here is needed: nix treats store paths named in `/proc/*/environ` (and open files, maps, executables) as runtime roots, and the app and everything below it carry the devshell's `PATH`, so a collection keeps the toolchain. Only paths a live process names are kept, so the flake inputs (the nixpkgs source, for one) are not, and the protection ends with the session. The roots below are for the **next start**, so it needs no download after a collection.

- **Profile.** For the `Flake` source only, `Source::prefix` runs `nix develop --profile <dir>/devshell --command`: a profile is a GC root. Every generation is kept, so a branch on an older lock finds its shell. Generations are mostly links, so the growth is accepted.
- **Inputs.** Once the app says `ready`, the pump runs `environment::root_flake_inputs` on a thread: unless `<dir>/devshell-inputs/<sha256 of flake.lock>/.complete` exists, it runs `nix flake archive --json` and `nix-store --add-root <name> --realise <path>` for each input (`input_roots`: nested names joined with dashes, the flake's own source left out). The links are made in place, since nix records an indirect root by the link's path, and the marker is written last. Failures only go to the log.

Nothing is pruned: `cargo clean` or `rm` frees it all, and a redirected directory keeps a deleted repository's roots. A `cargo clean` during a session costs at most one download at the next start, after a collection. A repository with no per-repository directory gets no roots. `bashInteractive` is not rooted, and nix falls back to `bash` on `PATH`.

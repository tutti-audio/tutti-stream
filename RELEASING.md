# Releasing

The crates of this repository depend on `tutti-units`, `tutti-buffers`, `tutti-rt`, `tutti-dsp` and
`tutti-audio-formats`, which are git dependencies pinned by revision until they are published, and
crates.io refuses a crate with a git dependency. Those repositories are released first.

The crates here have independent versions. release-plz bumps a crate only when it, or a crate of
this repository it depends on, changed, and publishes in dependency order.

`release.yml` runs only on a commit of `main` that the `ci` workflow passed, or by hand.

## Secrets and switches

- `CARGO_REGISTRY_TOKEN` (repository secret): publishes to crates.io.
- `RELEASE_PLZ_TOKEN` (repository secret): a personal access token or GitHub App token with contents
  and pull-requests write. The release PR is opened with it, because a pull request opened with
  `GITHUB_TOKEN` triggers no workflow and the required `CI result` check would never run on it.
- `RELEASE_ENABLED` (repository variable): both jobs of `release.yml` stay off until it is `true`.

## After the upstream crates are published

Make these changes in one pull request, before the first release:

1. In the root `Cargo.toml`, replace each `git` + `rev` entry by the published version, except
   `tutti-test-support`: it is `publish = false` upstream and stays a git dev-dependency without a
   `version`, so cargo strips it from a published manifest.
2. In `deny.toml`, remove the `allow-git` list.
3. In `.github/workflows/ci.yml`, remove `continue-on-error` from the `cargo package --workspace`
   step, and the steps that run `ci/check-revisions.sh` and its test.

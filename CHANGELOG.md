# Changelog

## [Unreleased]

## [0.0.6] - 2026-12-19

### Added
- Configuration key `job_runtime_class`: the RuntimeClass of the delegates' ordinary jobs (the sandbox keeps `sandbox_runtime_class`). Found by the first real pilot run: under the node's default `crun` handler a Go test that sends SIGTERM to its own subprocess fails with `permission denied` (AppArmor label `crio-default//&crun`); `runc` does not.

## [0.0.5] - 2026-12-18

### Added
- Configuration key `source_image`: a dedicated, digest-pinned image (`sh` and `tar` only) for the `source` init container. Unset, the first allowed image is used as before.

### Decided
- A job's log stays in `log_dir` on the seed's own volume and is served from there (`info_base_url`). The adapter holds no object-storage credential and has no S3 client: least privilege, and one fewer dependency in a process that runs untrusted-adjacent work.

## [0.0.4] - 2026-12-18

The cluster mode (FU-0253).

### Added
- `cluster`: `run_jobs` turns one run into Jobs behind the `JobRunner` trait: create the Job, wait for the `source` container, stream the commit's `git archive` into it, wait for the end, keep the log, answer the broker with exactly one `triggered` and one `finished` line. Sequential jobs stop at the first failure; a broken step deletes the Job it made; a name clash deletes nothing.
- `kube_runner` (cargo feature `cluster`): the Kubernetes implementation (kube 5.3.0, rustls, `ws` attach). The default build has no Kubernetes client.
- Configuration keys `log_dir` and `info_base_url`.
- `scripts/rehearse.sh`: 14 checks against a real cluster; passed on the node under the adapter's own ServiceAccount.

### Changed
- `rust-version` is 1.95 (kube's minimum); the MSRV job and CI test with and without the `cluster` feature; `cargo deny` checks all features, and `Apache-2.0 WITH LLVM-exception` is allowed.
- The workspace's `post-bootstrap/_prepared/ci/rbac.yaml` grants `get` as well as `create` on `pods/attach`: a WebSocket attach is a GET.

## [0.0.3] - 2026-12-10

Audit fixes (F1 to F7, F9, F10 of `docs/audit/ci-adapter-audit.md`) and the approvals source.

### Added
- `approvals`: who applied a label, read from the patch's operation log with `rad cob log` (format verified against `rad` 1.10.3 and kept as a real fixture). A label belongs to the author of the operation that added it; a later operation that leaves it out removes it; a merged history, an unreadable log or a failing `rad` approves nothing. Configuration keys `radicle_home` (also enables reading the spec from the commit) and `rad_path`.
- `proc`: every `git` and `rad` call runs under a deadline and an output limit.
- `.radicle/ci.yaml` format version 1 (`version:` key, default 1; another version is refused) and a specification in the README; unknown keys are refused.
- Fixtures of the real broker's push and patch request lines (`cibtool trigger --message`), with tests.
- `deny.toml` and a `cargo deny` CI job; an MSRV job (1.89); CI builds with a pinned toolchain.

### Changed
- A patch runs trusted only when both the patch's author and its newest revision's author are delegates; a revision without an author is not trusted (F2).
- The YAML parser is `serde-saphyr` (safe Rust, maintained) with hard limits: depth, nodes, no anchors or aliases (F4, F5). `serde_yaml_ng` is gone.
- The size of `.radicle/ci.yaml` is asked of `git` before it is read, and the read is cut off at the limit (F3).
- Error messages name the rule and a position, never a value from the input; reasons are cleaned of control characters before they are logged (F6).
- `CI_ADAPTER_CI_YAML` is honoured only with `--print-jobs` (F7).
- Exact dependency pins; `publish = false`; `rust-version` 1.89; `serde` 1.0.230 and `serde_json` 1.0.157 (the earlier pins were yanked or had advisories).
- The unused `info_base_url` key is removed (F10).

### Fixed
- A request that omits `repository.private` is treated as private and skipped (it was read as public): fail closed (audit F1).

## [0.0.2] - 2026-12-10

### Added
- `source`: reads `.radicle/ci.yaml` at the request's commit from the node's Radicle storage (`<radicle_home>/storage/<id>`), and builds the `git archive` command whose tar stream the cluster mode will write to the job's source container. The repository id and the commit are validated before they reach a path or a command line; `git` runs with an empty environment, no configuration files and no hooks. A commit without the file is a success with nothing to run; a commit the storage does not have is an error. New configuration key `radicle_home`. 7 tests (a real `git`, a throwaway repository, and the binary end to end).

## [0.0.1] - 2026-12-06

- First version (not released yet): the broker's request and response types, the trust policy (delegate, approved stranger, stranger; private repositories never run), the `.radicle/ci.yaml` parser with the operator's image allow-list, the hardened Job renderer and the
  binary with `--print-jobs`. 42 tests. The cluster mode and the approvals source are not built yet.

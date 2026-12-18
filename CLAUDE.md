# ci-adapter: agent context

**Purpose.** Radicle CI broker adapter: classify the author (delegate, approved stranger, stranger), then run the repository's CI as an ephemeral hardened Kubernetes Job. Rust, 0BSD, no JavaScript/TypeScript.

**Layout.** `src/event.rs` (the broker's request), `classify.rs` (the trust policy, D159), `spec.rs` (`.radicle/ci.yaml`, untrusted), `job.rs` (the hardened Job), `response.rs` (the two lines back), `config.rs` (operator settings), `approvals.rs` (who applied a label, from `rad cob log`), `source.rs` (the spec and the tar from the node's storage), `proc.rs` (bounded helper runs),
`cluster.rs` (one run as Jobs, behind the `JobRunner` trait, tested with a fake), `kube_runner.rs` (the Kubernetes implementation, cargo feature `cluster`), `main.rs` (stdin to stdout). `scripts/rehearse.sh` runs the cluster build against a real cluster. `tests/` has one file per module and `binary.rs` for the executable.

**Commands.** `cargo fmt --check && cargo clippy --all-targets --locked -- -D warnings && cargo test --locked && cargo deny check`; add `--features cluster` (and `--all-features` for deny) for the Kubernetes mode. MSRV is 1.95 (set by `kube`).

**Hard rules.** Standard output carries only broker responses (everything else to standard error). No secret, service-account token, host path, ConfigMap or Secret volume ever reaches a job pod: `tests/job.rs` asserts it, keep it so. A repository's file
can choose from a menu and never widen it. A label approves a run only when a delegate applied it and only for the commit it names. A private repository never runs. Errors never echo the broker's line or a file's text.

**Gotchas.** The wire names come from the broker's adapter guide and several fields are marked unfinished there: every field is optional and unknown ones are ignored, and `private` defaults to true. A label's applier is the author of the operation that added it (`rad cob log` prints newest first; a label operation replaces the whole set). `radicle-ci-broker` 0.32.1 has no `error` result: a crash is `failure`.

**Related.** Workspace ADR-0017 (git layer and CI), D159 (trust policy), `post-bootstrap/ci/` (namespaces, quotas and NetworkPolicies the Jobs rely on).

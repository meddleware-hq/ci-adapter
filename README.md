# ci-adapter

A [Radicle CI broker](https://radicle-ci-broker.liw.fi/) adapter that runs a repository's CI as an **ephemeral, hardened Kubernetes Job**, and decides who may run what.

The broker starts the adapter once per trigger, writes one line of JSON to its standard input and reads at most two lines (`triggered`, `finished`) from its standard output. In between, this
adapter answers the questions the broker's filters cannot: is the author a delegate, did a delegate approve this exact commit, and which pods may it run in?

## The trust policy

| Who asked | What happens |
| --- | --- |
| A **delegate** pushes a branch or opens a patch | runs in a hardened pod (`ci-jobs`): no secrets, no service-account token, egress only to the package mirrors |
| A **delegate** pushes a tag | belongs to the release lane (signing and publishing), which is not this adapter's job; it never starts a job for a tag |
| **Anyone else** opens a patch | nothing runs until a delegate labels it `ci-approved:<commit>`; then it runs in a **sandboxed** pod (VM-grade runtime, no network, no secrets) |
| **Anyone else** pushes or tags | never runs |
| A **private** repository | never runs (Radicle's transport for private repositories is not safe) |

A label counts only if a delegate applied it, only for the commit named in it, and only while it is still on the patch: the adapter reads the patch's operation log with `rad cob log`, credits each label to the author who added it, and counts a label removed and re-added by someone else as theirs. A patch runs trusted only when **both** the patch's author and its newest revision's author are delegates (a stranger's revision on a delegate's patch, or a delegate's on a stranger's, needs an approval). A merged history, an unreadable log or a failing `rad` approves nothing. A new revision needs a new approval.

## What a job can do

Read `.radicle/ci.yaml` from the tested commit (untrusted input). It cannot widen anything: every other field of the Job (security context, volumes, namespace, deadline, runtime class)
is fixed in [`src/job.rs`](src/job.rs) and asserted field by field in [`tests/job.rs`](tests/job.rs).

### The `.radicle/ci.yaml` format (version 1)

```yaml
version: 1              # optional; 1 is the only version, a later one is refused
jobs:                   # 1 to 8 jobs, run one after another
  - name: test          # 1 to 20 lower-case letters, digits or dashes; unique; becomes part of the Job's name
    image: registry.example/ci/node@sha256:<64 hex>   # one of the operator's allowed images, by digest
    run:                # 1 to 64 shell lines of at most 2000 characters, run in order with `set -eu`
      - npm ci
      - npm test
    resources: small    # small (1 CPU, 2 GiB, 30 min), medium (2, 4, 60) or large (4, 8, 120)
    needs_network: none # none (default) or mirrors (a delegate's job only; the sandbox never has a network)
```

An unknown key is an error (a typo does not fall back to a default). The file is parsed with hard limits (nesting depth, node count, no anchors or aliases, 64 KiB), so a hostile file stops at once.

## Configuration (`CI_ADAPTER_CONFIG`, a YAML file)

| Key | Default | Meaning |
| --- | --- | --- |
| `allowed_images` | required | The images a job may use, each `registry/path@sha256:<64 hex>`. At least one. |
| `source_image` | first allowed image | The `source` init container's image, `registry/path@sha256:<64 hex>`: it needs `sh` and `tar` and nothing else, so a small dedicated image is advised. When unset the first allowed image is used and must carry both. |
| `jobs_namespace` | `ci-jobs` | Where a delegate's jobs run. |
| `sandbox_namespace` | `ci-sandbox` | Where approved strangers' jobs run. |
| `sandbox_runtime_class` | `kata` | The RuntimeClass of the sandbox (`gvisor` if Kata cannot be used). |
| `job_runtime_class` | unset | The RuntimeClass of the delegates' ordinary jobs (unset: the node's default). Name `runc` on a node whose default `crun` runs containers under a stacked AppArmor profile that refuses a process the signal to its own child. |
| `radicle_home` | none | The node's `RAD_HOME`. Needed to read `.radicle/ci.yaml` from the commit and to read approvals; without it nothing runs (a stranger's patch always waits). |
| `rad_path` | `rad` | The `rad` program used for `rad cob log`. |
| `log_dir` | none | Where each job's log is kept, as `<job name>.log`. Logs are untrusted text and never go to standard output. |
| `info_base_url` | none | The base of the `info_url` the broker shows; the run id is appended. |

```yaml
allowed_images:
  - registry.example/ci/node@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
radicle_home: /var/lib/radicle
```

Environment: `CI_ADAPTER_CONFIG` (path of that file) and, with `--print-jobs` only, `CI_ADAPTER_CI_YAML` (a spec to use instead of the commit's).

## Build and test

```sh
cargo fmt --check && cargo clippy --all-targets --locked -- -D warnings && cargo test --locked && cargo deny check
cargo clippy --all-targets --locked --features cluster -- -D warnings && cargo test --locked --features cluster && cargo deny --all-features check
```

The Kubernetes client is behind the cargo feature `cluster` (`cargo build --release --features cluster`); without it the binary answers a run that would start a Job with a failure that says so.

`scripts/rehearse.sh <binary> <image@sha256:digest>` runs the cluster build against a real cluster, as the broker would (two commits, one that passes and one that fails, and a repeat that must clash): 14 checks, including that the commit's files arrive through `pods/attach`, that the pod has no ServiceAccount token and that the log is kept. Run it under the adapter's own ServiceAccount (an impersonating kubeconfig) to prove its RBAC.

`ci-adapter --print-jobs` (with `CI_ADAPTER_CONFIG`, and optionally `CI_ADAPTER_CI_YAML`) prints the Jobs a request would create instead of answering the broker. The minimum supported Rust version is 1.95 (CI tests it; `kube` sets it).

## Status

0.0.x: the policy, the approvals reader, the spec parser (with hard limits), the Job renderer, the broker protocol, the reading of the spec and the tar of the commit from the node's Radicle storage, and the cluster mode are built and tested (the approvals reader against real `rad` 1.10.3 output; the cluster mode against a fake runner and, with `scripts/rehearse.sh`, against the live node's `ci-jobs`, 2026-12-18). The cluster mode creates the Job, streams `git archive` into the `source` container over `pods/attach`, follows the Job, keeps the log in `log_dir` and answers the broker with one `triggered` and one `finished` line. Jobs of one run run in order and stop at the first failure.
Logs stay in `log_dir` (no object-storage upload, by decision: the adapter holds no storage credential). **Not built yet:** the dependency-fetch step for the sandbox tier (a pod with mirror access that fills a volume the Kata pod then mounts read-only; it needs Kata to be tested) and the sandbox runtime itself (Kata is not installed on the node; ADR-0017, follow-up FU-0253). Licence: 0BSD.

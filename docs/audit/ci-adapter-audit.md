# Security Audit — `ci-adapter`

**Classification:** Internal security review (first pass of the code that exists; the design is ADR-0017, Proposed; the external review is informational under ADR-0009, gate G4 is not a launch gate)
**Project:** ci-adapter  (the Radicle CI broker adapter: for each trigger it decides who may run what, in which tier (delegate, approved stranger, stranger), reads `.radicle/ci.yaml` from the node's Radicle storage and renders the
  hardened Kubernetes `Job` that would run it. Planned, not built: creating the Jobs through the Kubernetes API, streaming the source into the job, the approvals source and the release lane)
**Project type:** Rust crate (library + one binary, a short-lived process started once per event by the broker)
**Template:** AUDIT_TEMPLATE.md (2026-11-01) + AUDIT_TEMPLATE_RUST.md (2026-10-08) + AUDIT_TEMPLATE_AUTH.md (2026-10-08) + AUDIT_TEMPLATE_IMG.md (2026-10-08, the job pod's image rules only; the adapter has no image yet) +
  AUDIT_TEMPLATE_CONF.md (2026-11-26) + AUDIT_TEMPLATE_DOCS.md (2026-11-20) + AUDIT_TEMPLATE_IOP.md (2026-11-19).
  Not triggered: PRIV (nothing is stored or sent; the only person-linked value is a Radicle DID, a public key, printed in a skip reason on standard error; the record-of-processing row for the node, broker and report pages comes with the seed work, FU-0254);
  RFC (the broker protocol and `.radicle/ci.yaml` are Radicle's and ours, not a standards body's; the OCI digest syntax is checked in `spec.rs`); GO, TS, VUE, A11Y, SITE (no such code); PX (nothing is forwarded);
  DB, SUI, SC, SEAL, WAL, CF, OPS, HOST (none touched); PLATFORM (the namespaces, quotas, policies and RBAC it relies on are `post-bootstrap/_prepared/ci/`, audited with the platform).
**Deployment status:** `0.0.2` in `Cargo.toml` (CHANGELOG 2026-12-10); `main` is `275d6c4`; no tag, no release workflow, no crate and no image exist; GitHub repository `meddleware-hq/ci-adapter` exists (CI green per FU-0253). Nothing runs on the node:
  Radicle, the broker, Kata and the CI namespaces are planned (`post-bootstrap/_prepared/ci/` is "prepared, not applied", FU-0254); the library answers every run that would start a Job with a failure that says the cluster mode is not built.
**Review date:** 2026-12-10
**Reviewer:** Internal review
**Severity ceiling:** High — this program decides which code runs next to the git node and the cluster; a flaw that ran a stranger's code in the trusted tier, or let a private repository run, would hand hostile code more than the sandbox allows.
  Realised ceiling at this pass: **Medium** (F1, and F2 which is latent until an approvals source exists); no way was found to run a stranger's code today (nothing starts a Job at all).
**Status:** first-pass baseline (2026-12-10) of the implemented part; F1 to F7, F9 and F10 RESOLVED (2026-12-10, 0.0.3), two DEFERRED to open follow-ups (F8, F11), four Positive

**Toolchain:** `rust-version = "1.88"`, edition 2024 (`Cargo.toml`); CI uses the unpinned `stable` toolchain and has no MSRV job (F9)   **Crates published:** no, but `publish = false` is not set (F9)
**Runtime:** none: a synchronous `std` process per event (no async runtime, no network); `panic` is the default `unwind`, release `overflow-checks` off, `opt-level = "s"`, `lto`, `strip`; `unsafe_code` is not forbidden (the crate has none; its YAML parser's dependency does)
**Auth role(s):** authorization decision point (the trust policy) and, once the cluster mode exists, a Kubernetes API client with a ServiceAccount (`post-bootstrap/_prepared/ci/rbac.yaml`, prepared)
**Identity provider:** none; identities are Radicle DIDs taken from the broker's message; the delegate list comes from the same message
**Token formats:** none today; the planned credential is the `ci-adapter` ServiceAccount's projected token, mounted in the `source` pod
**Signing / client credentials:** none held
**Authorization model:** three tiers: delegate (trusted pods), approved stranger (sandboxed pods), everyone else (never); a label `ci-approved:<commit>` applied by a delegate; the spec can only choose from a menu
**Images / base / runtime user:** the adapter has no image yet (it will ship inside the Radicle node image with the broker, FU-0254); the Jobs it renders run as `65532` with a read-only root, images chosen from the operator's digest-pinned list
**Deployed by:** not deployed   **Build args:** none

**Front matter (DOCS, IOP, CONF):**

| Field | Value |
| --- | --- |
| Documentation status | `check-docs.mjs --report ci-adapter` (read-only, 2026-12-10): 28 files, 26 measured, 26 meet the thresholds, header and declaration docs 100 %, 0 TODOs, 0 broken links |
| Required documents | README, CHANGELOG, CONTRIBUTING (4 lines), LICENSE (0BSD), CLAUDE.md, AGENTS.md, SECURITY.md present; SECURITY.md lacks Supported versions and Disclosure (F10) |
| Data a person can take away | none held |
| APIs others build on | the broker adapter protocol (one JSON line in, two out, defined by `radicle-ci-broker` 0.32.1) and the `.radicle/ci.yaml` format (ours: described in the README prose only, no version field or schema, F10) |
| Third-party dependencies | exit-register rows "Radicle", "Radicle CI broker and `ci-adapter`", "Kata Containers" (`DEPENDENCY_EXIT_REGISTER.md:40-42`, all "planned") |
| Configuration surface | `CI_ADAPTER_CONFIG` (path of the operator's YAML), `CI_ADAPTER_CI_YAML` (override), flag `--print-jobs`; keys `jobs_namespace`, `sandbox_namespace`, `sandbox_runtime_class`, `allowed_images`, `radicle_home`, `info_base_url` (`src/config.rs`; only `radicle_home` and the two variables appear in the README; F10) |
| Values that can carry a credential | none by design (an image reference could carry userinfo; it is echoed in one error, F6) |
| Echo check | `tests/event.rs::garbage_is_malformed_and_the_error_does_not_echo_the_line` covers a non-JSON line only; a typed JSON value is echoed (F6) |

---

## Executive summary

`ci-adapter` is a small program whose design is the right one: one pure function (`classify`) decides before anything is read or rendered, the repository's file can only choose from a menu, the Job's isolation is written out field by field and
asserted field by field, nothing from a stranger's repository reaches a shell or a path unchecked, and every failure ends in a `failure` answer that the broker can read. What exists is the policy, the parser, the renderer, the reader of the node's
storage and the protocol; no Job is created, no approval can be read (`NoApprovals`, `main.rs:22-30`), so no stranger's code can run and nothing a delegate pushes runs either. Most of what ADR-0017 promises is therefore a gate, not a property.

What the code review and the probes found:

- **F1 (Medium):** `repository.private` defaults to false when the field is absent (`event.rs:49-51`): a private repository whose message lacks the field, or names it differently from the guessed wire name, is classified as public and a Job is rendered (reproduced).
- **F2 (Medium, latent):** the policy keys on the patch's author, not on each revision's, and on "who ever applied the label"; whether Radicle lets someone else add a revision to a delegate's patch, and how a removed label looks in the patch object, was not checked (`rad` is not installed).
- **F3, F4, F5:** the spec is buffered whole before the 64 KiB check (a 1.8 MB repository made it hold 393 MB), nested YAML parses in quadratic time (64 KiB took 3.6 s in a release build), and the parser is the unmaintained `unsafe-libyaml` (RUSTSEC-2024-0449) with no advisory gate in CI.
- **F6, F7:** error messages repeat parts of the input although `SECURITY.md` says they never do, and the `CI_ADAPTER_CI_YAML` override replaces the commit's spec in a normal run.
- **F8 to F11:** the job name is ten hex digits of the commit only, CI and release hygiene gaps, documentation and configuration drift, and what is not built.

**Read:** every source file and test, the README, SECURITY, CLAUDE, CHANGELOG, CONTRIBUTING, Dependabot, the workflow, `Cargo.toml` and `Cargo.lock`; ADR-0017, D158 to D160, FU-0253 to FU-0257, `post-bootstrap/_prepared/ci/{README,rbac,networkpolicy,quota-and-limits,priority-and-runtime}`,
`DEPENDENCY_EXIT_REGISTER.md`. **Run (2026-12-10, scratch `CARGO_TARGET_DIR`, offline):** `cargo test --locked` (49 passed), `cargo clippy --all-targets --locked -- -D warnings` (clean), `cargo fmt --check` (clean), `cargo build --release`,
`cargo deny --offline check advisories` with no configuration file (**fails**: RUSTSEC-2024-0449; advisory database commit of 2026-12-04), `check-docs.mjs --report`, and probes with the release binary against throwaway files and a throwaway bare repository (Section C.2).
**Not run:** the manifests' own test (`ci_manifests_test.sh`, needs a renderer), licences, bans and sources checks of `cargo deny`, anything with a real broker, Radicle node, cluster, Kata or image (none exists).

**Dispositions (15 findings):** RESOLVED 9 (F1 to F7, F9, F10; 0.0.3) · DEFERRED 2 (F8, F11) · OPEN 0 · Positive 4 (F12 to F15). **Counts by severity:** Medium 2 · Low 8 · Info 1 · Positive 4.

## Threat model / trust boundaries

| Actor | Holds / proves | Can do | Bounded by |
| --- | --- | --- | --- |
| A stranger | a Radicle identity (a key) | open a patch, push a branch or tag (to their own fork or as a peer), label their own patch | pushes and tags never run; a patch waits for a delegate's label on that exact commit (`classify.rs`) |
| An approved stranger | a patch a delegate labelled | run code in the sandbox tier | Kata pod, `ci-sandbox`, no network, no token, no secrets (renderer; manifests prepared) |
| A delegate | a delegate key | push and patch into the trusted tier; tag into the release lane | trusted pods: no secrets, no token, egress only to the mirrors; the adapter starts nothing for a tag |
| Author of `.radicle/ci.yaml` | text the adapter parses | choose image (from the list), resource class, shell lines, `network: mirrors` (trusted only) | `spec.rs` menu; fixed fields in `job.rs`; size and parse limits (F3, F4) |
| The Radicle node and peers | refs and objects in storage; an unencrypted transport (disclosure 2026-09-23) | withhold or delay refs; not forge signed ones | signed refs; public repositories only; GitHub stays authoritative (D158, FU-0256) |
| The CI broker | writes the request line | name the author, delegates, commit | trusted local process; its field names are unverified against a real line (F1, F2) |
| The operator | the adapter's YAML, the environment | set images, namespaces, runtime class | digest pinning at load (`config.rs:54`); the override variable (F7) |
| Job pod code | its own container | use CPU, memory, the allowed network | non-root, read-only, no capabilities, deadline, quota, NetworkPolicy; for strangers a VM kernel |
| Rust crates, the toolchain | the code compiled | everything in the process | `Cargo.lock`, Dependabot; no advisory gate, an unmaintained parser (F5) |

### Identity and credential matrix (AUTH lens)

| Credential | Holder | Confers | Compromise impact | Rotation / revocation |
| --- | --- | --- | --- | --- |
| Author DID, delegate list | the broker's message | the tier of a run | a forged message runs code in the trusted tier | the broker is a local process; signed refs upstream; F1, F2 |
| Approval label `ci-approved:<commit>` | the patch object | one sandboxed run of that commit | an approval for an unreviewed commit | per commit; semantics unverified (F2) |
| `ci-adapter` ServiceAccount token (planned) | the `source` pod | create and watch Jobs, read pods and logs, attach, in two namespaces | create arbitrary Jobs in `ci-jobs` and `ci-sandbox` | Role in `rbac.yaml`: no Secrets, nothing cluster-wide, nothing in `ci-release`; not applied |
| The operator's image list | the adapter's YAML | which images a job may use | a mutable image in the list | digests only; Dependabot cannot move them |

## Severity scale

Critical / High / Medium / Low / Info / Positive (unchanged across the corpus).

## Scope

**In scope (`main` = `275d6c4`):** `src/**`, `tests/**`, `Cargo.toml`, `Cargo.lock`, `.github/**`, `README.md`, `SECURITY.md`, `CLAUDE.md`, `CHANGELOG.md`, `CONTRIBUTING.md`. **Read for context:** ADR-0017, D158 to D160 (`LENS_GROUNDING_LOG.md`), FU-0253 to FU-0257,
`post-bootstrap/_prepared/ci/*`, the exit register, `docs/STATE.md`. **Out of scope:** the Radicle node, the broker, Kata, Kubernetes, the release lane (a separate component, FU-0255), the live cluster (none of this exists there).

| Command (2026-12-10) | Result |
| --- | --- |
| `cargo test --locked --offline` | **49 passed** (binary 5, classify 14, event 5, job 9, source 7, spec 9); the library and binary unit-test targets hold none |
| `cargo clippy --all-targets --locked --offline -- -D warnings`; `cargo fmt --check` | clean (local cargo is a nightly; CI uses stable) |
| `cargo deny --offline check advisories` (no `deny.toml`, default configuration) | **FAILED**: `unsafe-libyaml 0.2.11` unmaintained, RUSTSEC-2024-0449, via `serde_yaml_ng 0.10.0` (F5) |
| `node scripts/check-docs.mjs --report ci-adapter` | 26 of 26 measured files meet the thresholds |
| probes with `target/release/ci-adapter` (scratch) | see C.2 |
| licences, bans, sources; manifests test; anything live | **not run** |

## Findings

### F1 — A missing `private` flag is read as a public repository
**Severity:** Medium   **Disposition:** RESOLVED (2026-12-10, unreleased)
**Where:** `src/event.rs:49-51` (`#[serde(default)] pub private: bool`), `src/classify.rs:67` (the first rule); header `src/event.rs:5-8`; tests `tests/classify.rs:111-118` (explicit `private: true` only).
**Issue:** the broker's wire names come from its adapter guide, which the file's own header says marks several fields unfinished, and no real broker line has been captured (the `tests/fixtures/` the header names does not exist; `tests/common/mod.rs` builds the JSON inline). Every field is optional with a default; most defaults fail closed (no `delegates` means nobody is a delegate, no author means a skip) but `private` defaults to **false**. A request without the field, or with it under another name, runs a private repository: a delegate's push rendered a Job (probe).
**Impact:** D158 says private repositories never run because Radicle's transport for them is unsafe; the rule holds only as long as the broker's field is named exactly so and always present. Nothing runs today (no cluster mode), so this is a latent failure of the first rule in the policy.
**Remediation:** `private` now defaults to true when the message omits it (`assume_private` in `src/event.rs`), so a request that does not say is skipped; `tests/classify.rs::a_request_that_omits_private_is_treated_as_private` covers it (50 tests, clippy and fmt clean). Replacing the inline JSON by a captured broker line stays with FU-0253 (W3.7).

### F2 — Approval and authorship rest on Radicle behaviour that was not checked
**Severity:** Medium (latent: no stranger's run is possible until an approvals source exists)   **Disposition:** RESOLVED (2026-12-10, ci-adapter 0.0.3)
**Where:** `src/classify.rs:55-57,95-120` (`Approvals`, `by_delegate`), `src/event.rs:141-160` (`author()` is the patch's author; `commit()` is the newest revision's `oid`), `src/event.rs` `Revision.author` (parsed, never read), `src/main.rs:22-30` (`NoApprovals`).
**Issue:** (a) a patch event is judged by the **patch's** author, but the commit that runs is the **newest revision's**; the revision's own author is parsed and never compared. If Radicle lets someone other than the patch author add a revision, a stranger's revision on a delegate's patch would run in the trusted tier. (b) The `Approvals` trait returns "the DIDs that applied the label"; `classify` accepts the label when any delegate is among them, so a delegate's later removal of the label, and a re-add by the author, is not representable. (c) The tests use a stub that answers with fixed DIDs (`tests/common/mod.rs`); the real source needs `rad` to see the collaborative object, which is not installed until W3.1 (FU-0253 progress). The choice to run exactly the commit the label names is right: the label and the run use the same `commit` value.
**Impact:** if (a) or (b) is true of Radicle, the central promise of D159 (a stranger's code runs only with a delegate's approval of that exact commit) has a hole that the current tests cannot see. Unverified, so not a confirmed defect.
**Remediation:** when the COB reader is written, compare the author of the newest revision with the delegates (or require the patch author to equal it), take the label's effective applier from the current object, add the negative tests (stranger revision on a delegate patch; label removed and re-added by the author), and amend FU-0253's Verify line to include them.
**Resolution (2026-12-10, 0.0.3):** Approvals are read from the patch's operation log (`src/approvals.rs`, format verified against `rad` 1.10.3 and kept as a fixture); a label is the applier's only while it is on the patch, a re-add by someone else is theirs, a merged history approves nothing; a patch runs trusted only if the patch's author **and** its newest revision's author are delegates. Tests: `tests/approvals.rs`, `tests/classify.rs`. Still to prove live: the negative tests of W3.7 with a second Radicle identity (FU-0253).

### F3 — The spec is read whole into memory before its size is checked
**Severity:** Low   **Disposition:** RESOLVED (2026-12-10, ci-adapter 0.0.3)
**Where:** `src/source.rs:86-98` (`Command::output()` then `out.stdout.len() > MAX_SPEC_BYTES`); the doc comment at `source.rs:16` ("this stops `git` output being buffered without a bound") and the module claim.
**Issue:** `output()` collects all of `git show`'s stdout before the length test; the test only refuses what is already in memory. A bare repository of 1.8 MB holding a 400 MB `.radicle/ci.yaml` made the adapter reach 393 MB resident before answering "larger than 65536 bytes" (probe). There is no timeout on any `git` child either.
**Impact:** a repository whose blob compresses a thousand to one can exhaust the memory of the process, which will share a pod with the Radicle node (ADR-0017, the `source` namespace); today only a delegate's commit reaches it, after approval a stranger's patch does.
**Remediation:** ask `git cat-file -s` first and refuse above the cap, or read the child's stdout through `take(MAX_SPEC_BYTES + 1)`; give each `git` child a deadline; cap `git archive`'s stream when the cluster mode streams it.
**Resolution (2026-12-10, 0.0.3):** `source::read_ci_yaml` asks `git cat-file -s` first and refuses above 64 KiB, then reads through `proc::run_limited` (output cap, 10 s deadline). Tests: `an_oversize_spec_is_refused_by_size`, `tests/proc.rs`.

### F4 — Parse time grows with the square of the nesting depth
**Severity:** Low   **Disposition:** RESOLVED (2026-12-10, ci-adapter 0.0.3)
**Where:** `src/spec.rs:87` (`serde_yaml_ng::from_str`), `src/source.rs:17` (64 KiB cap, bypassed by F7's override).
**Issue:** a file of nested flow sequences (`jobs: [[[…]]]`) in the permitted 64 KiB takes 3.6 s in a release build and 13.5 s in a debug build (release: 16,000 levels 0.96 s, 32,000 levels 3.6 s; a 200 KB file did not finish in 60 s in the debug build). The alias-expansion case (`&a` anchors repeated ten deep) finished in 0.01 s. There is no depth limit and no timeout.
**Impact:** a spec author ties up a CPU for seconds per event; the broker starts one process per event. Authors are delegates, or approved strangers once approvals exist.
**Remediation:** reject a file whose flow nesting exceeds a small bound before parsing (count `[`/`{` depth) or move to a parser with a depth limit (F5), and run the adapter under a deadline.
**Resolution (2026-12-10, 0.0.3):** The parser has a budget (depth 12, flow nesting 12, 5,000 nodes, no anchors or aliases, one document): 30,000 nested brackets are refused in well under a second (`tests/hardening.rs`).

### F5 — The YAML parser is unmaintained and no CI job checks advisories
**Severity:** Low   **Disposition:** RESOLVED (2026-12-10, ci-adapter 0.0.3)
**Where:** `Cargo.toml` (`serde_yaml_ng = "0.10.0"`), `Cargo.lock` (`unsafe-libyaml 0.2.11`), `.github/workflows/rust-ci.yml` (fmt, clippy, test only; no `deny.toml`).
**Issue:** the parser of untrusted text is a machine translation of libyaml into unsafe Rust whose repository was archived in March 2024 (RUSTSEC-2024-0449, "no safe upgrade available"; the advisory suggests `saphyr` or `noyalib`). The RUST lens requires `cargo audit` and `cargo deny` in CI; the other Rust services run `cargo deny` with yanked and unmaintained denied.
**Impact:** a bug found later in the parser will not be fixed upstream, and nothing in CI would flag a new advisory in any dependency. Exposure is bounded by the order of work: the file is parsed only after the policy has let the run through.
**Remediation:** add `deny.toml` and a `cargo deny check` job as in `wallet-oidc`, decide on a maintained parser (the format is small: a list of five-field objects), and keep F4's bounds whichever parser stays.
**Resolution (2026-12-10, 0.0.3):** Replaced `serde_yaml_ng` with `serde-saphyr` 3.0.0 (safe Rust, maintained; MIT or Apache-2.0); `deny.toml` and a `cargo deny` CI job added (advisories, yanked, unmaintained, licences, sources).

### F6 — Error messages repeat parts of the input, against `SECURITY.md` invariant 4
**Severity:** Low   **Disposition:** RESOLVED (2026-12-10, ci-adapter 0.0.3)
**Where:** `src/event.rs:118-136` (the serde error and the request kind), `src/spec.rs:95-100,104-108` (job name and image), `src/config.rs:55-57` (an allowed image), `src/classify.rs:89-92,116-118` (author id, label); `src/main.rs:32-34` (`eprintln!` of every reason); `SECURITY.md` invariant 4; `spec.rs` doc ("never the file's text").
**Issue:** probes: a request with `"repository": "TOPSECRETVALUE"` printed `invalid type: string "TOPSECRETVALUE", expected struct Repository`; `"request": "TOPSECRETKIND"` printed `unsupported request kind 'TOPSECRETKIND'`; a job name containing an escape sequence was printed raw (`SECRET^[[31m…`). Standard output stays clean (the reasons go to standard error), so the invariant's first half holds and its second half ("errors never echo input") does not. The skip reason is not sent to the broker at all (`Response` has no field for it), so the documentation's "shown on the broker's report page" (`classify.rs` `Decision::Skip`, module text) is also not true yet.
**Impact:** log injection and disclosure of broker or spec fragments into the node's container log; the values are DIDs, job names and images chosen by delegates or approved authors, so the harm is limited to terminal escapes and log forging.
**Remediation:** report the rule and the key, not the value; escape or drop control characters in anything printed; add an echo test that feeds a typed value, an unknown kind and a hostile job name; correct the two documents.
**Resolution (2026-12-10, 0.0.3):** Messages name the rule, a position or a job number, never a value; reasons are cleaned of control characters before they are logged (`response::printable`); the raw request line is not logged. Tests: `spec_errors_never_repeat_the_file`, `config_and_request_errors_never_repeat_their_input`. The skip reason still goes to standard error only (the broker's `Response` has no field for it); the module text was corrected.

### F7 — The `CI_ADAPTER_CI_YAML` override works in a normal run
**Severity:** Low   **Disposition:** RESOLVED (2026-12-10, ci-adapter 0.0.3)
**Where:** `src/main.rs:91-96` (read the named file whenever the variable is set and readable), `main.rs:8` and `README.md` ("for `--print-jobs`"); `tests/binary.rs` (sets it in every run).
**Issue:** the variable stands in for the commit's `.radicle/ci.yaml` in any mode, not only with `--print-jobs`; probe: with `radicle_home` set, a file named in the variable was used instead of the commit's. The size cap of `source.rs` does not apply to it, and the allow-list still does. The broker starts the adapter with its own environment, so only the operator can set it.
**Impact:** a test hook in the production path (the base template asks that a test-only mode cannot be enabled in a production build); an environment leak of this variable in the broker's unit would make every run use one spec.
**Remediation:** honour it only with `--print-jobs`, or put it behind a feature that the release build omits.
**Resolution (2026-12-10, 0.0.3):** `CI_ADAPTER_CI_YAML` is honoured only with `--print-jobs` (`the_spec_override_works_only_with_print_jobs`).

### F8 — The Job name is ten hex digits of the commit and nothing else
**Severity:** Low   **Disposition:** DEFERRED (FU-0253)
**Where:** `src/job.rs:41-45` (`ci-<first 10 characters of the commit>-<job name>`), the comment at `job.rs:57` ("a retried trigger finds the same Job rather than making a second").
**Issue:** the name carries 40 bits of the commit, no repository and no run: the same commit in two repositories (a fork) and the same job name map to one Job in one namespace; a commit whose first ten digits are chosen by someone else (about 2^40 attempts) can collide with another approved run in `ci-sandbox`; a re-trigger within the 600 s time-to-live finds the finished Job and would report its old result. Tiers are in separate namespaces, so a stranger cannot reach a trusted name.
**Impact:** wrong results reported to the broker for a colliding run; no crossing of tiers. It matters once the cluster mode creates and looks up Jobs (not built).
**Remediation:** with the cluster mode, name the Job from a hash of repository id, full commit, job name and a run counter, and treat `AlreadyExists` as a failure unless the stored commit annotation and run match.

### F9 — CI and release hygiene
**Severity:** Low   **Disposition:** RESOLVED (2026-12-10, ci-adapter 0.0.3)
**Where:** `.github/workflows/rust-ci.yml:28-29` (unpinned `stable`), `Cargo.toml` (no `publish = false`; caret requirements such as `serde = "1.0.229"`), `.github/dependabot.yml:2` ("crate versions are pinned exactly").
**Issue:** no MSRV job although `rust-version = "1.88"` is declared (the local run used a nightly); caret requirements, not the exact `=` pins the fleet uses (the comment says exact); `cargo publish` would not be refused. CI is otherwise as the base asks: actions by full SHA, `contents: read`, `--locked`, Dependabot for cargo and actions, `DO_NOT_TRACK`. There is no release workflow because nothing is released.
**Impact:** a lockfile bypass or a wrong toolchain is not caught; an accidental crate publish is possible.
**Remediation:** add `publish = false`, an MSRV job on 1.88, the `=` pins (or correct the comment) and a pinned dated toolchain.
**Resolution (2026-12-10, 0.0.3):** `publish = false`, exact `=` pins, `rust-version` 1.89 with an MSRV job, CI builds with a dated toolchain (`RUST_TOOLCHAIN` 1.98.1). Dependabot cannot move the toolchain: it is moved on purpose.

### F10 — Documentation and configuration drift
**Severity:** Low   **Disposition:** RESOLVED (2026-12-10, ci-adapter 0.0.3)
**Where:** `README.md` (config keys, `.radicle/ci.yaml` format), `src/config.rs:28-29` (`info_base_url` parsed, never read), `SECURITY.md` (no Supported versions or Disclosure), `src/event.rs:5-8` (names a fixtures directory that does not exist), `docs/STATE.md:170`, D159 and FU-0253's heading ("local only, 42 tests"; the repository is public and has 49 tests), `CONTRIBUTING.md` (4 lines, no house rules).
**Issue:** the six configuration keys, their defaults and effects are described only in code comments; no example file exists; one key does nothing; the format of `.radicle/ci.yaml` (a field list in prose, no version, no schema) is the repository's own interface and is not specified as the IOP and RFC lenses ask for a self-defined format.
**Impact:** an operator cannot configure the adapter from the documents; a self-hosted pipeline cannot rely on a stable spec format.
**Remediation:** a configuration table and an example in the README, remove or wire `info_base_url`, a short format specification with a `version` key, the two missing `SECURITY.md` sections, the corrected counts, and the CONTRIBUTING house rules.
**Resolution (2026-12-10, 0.0.3):** README: configuration table, example, the `.radicle/ci.yaml` format with a `version` key (1); `info_base_url` removed; SECURITY.md gained Supported versions and Disclosure; CONTRIBUTING has the house rules; the counts are current.

### F11 — What is not built, and the gates that follow
**Severity:** Info   **Disposition:** DEFERRED (FU-0253, FU-0254, FU-0255, FU-0257)
**Where:** `src/main.rs:146-165` (every run that would start a Job answers `failure`), `post-bootstrap/_prepared/ci/README.md`, ADR-0017.
**Issue:** not built: cluster mode (create Jobs, `pods/attach` of the source tar, follow pods, copy logs) and ordering of a run's jobs (FU-0253; the `source` init container runs the first allowed image, which therefore needs `tar`, FU-0253 progress); the approvals reader (F2); the Radicle node and broker image, the `source` and `ci-*` manifests and Kata (FU-0254; "prepared, not applied"); the release lane, `git verify-tag` of a delegate's tag (ADR-0017 point 5, the adapter currently only classifies a tag as `Lane::Release`) and the consensus builds (FU-0255); later pieces (FU-0257); a Radicle release that fixes the unencrypted transport (FU-0256, external). Every statement in ADR-0017 about isolation is a plan until the negative tests of W3.7 run.
**Impact:** none now (nothing runs); each item is a gate in Section D.
**Remediation:** as the follow-ups say; this audit is re-verified at W3.7 and again after the pilot review.

### F12 — Positive: the trust policy is one pure function that denies by default
**Severity:** Positive
**Where:** `src/classify.rs:66-125`; `tests/classify.rs` (14 tests).
**Evidence:** rules in order: a private repository, a missing author or commit, a commit that is not at least seven hex digits, an unknown event type: skip; a stranger's push or tag: skip; a delegate's tag: release lane, no Job; a stranger's patch: skip unless the exact label is present **and** a delegate is among its appliers, then the sandbox tier only; only the DID is compared (the alias is never trusted, tested). The commit the label names is the commit that runs. Unknown event types and unknown JSON fields cannot start a run.

### F13 — Positive: the Job is hardened field by field and the spec cannot widen it
**Severity:** Positive
**Where:** `src/job.rs:47-155`, `src/spec.rs:81-121`; `tests/job.rs` (9), `tests/spec.rs` (9).
**Evidence:** `automountServiceAccountToken` false, no host network, PID or IPC, `restartPolicy` `Never`, `runAsNonRoot` with uid and gid 65532, `RuntimeDefault` seccomp, every container: no privilege escalation, not privileged, read-only root, all capabilities dropped; only two `emptyDir` volumes (no Secret, ConfigMap or host path, asserted); `backoffLimit` 0, `activeDeadlineSeconds` 30, 60 or 120 minutes, `ttlSecondsAfterFinished` 600, priority class `ci-low` (the manifests' own test cross-checks it, `ci_manifests_test.sh:71-73`); the sandbox tier gets its own namespace, the runtime class and `network: none` whatever the file asks; the file chooses only an image that equals an allowed digest-pinned entry (a tag is refused), a class of three, at most 8 jobs and 64 lines of 2000 characters, names of 20 DNS-label characters that cannot repeat.

### F14 — Positive: the source of a commit is read without a shell, a path trick or ambient configuration
**Severity:** Positive
**Where:** `src/source.rs:20-56,62-116`; `tests/source.rs` (7, with a real `git`).
**Evidence:** the repository id must be `rad:` plus letters and digits only (no separator, `.` or `..` can name another path), the commit exactly 40 or 64 hex digits, the command is built from arguments (no shell), `git` runs with an empty environment, `GIT_CONFIG_NOSYSTEM`, a null global configuration, hooks disabled and no terminal prompt; a missing file is "no CI", a missing commit is an error; the archive command is only constructed here (the stream is written by the cluster mode).

### F15 — Positive: the protocol discipline always gives the broker a readable answer
**Severity:** Positive
**Where:** `src/main.rs:32-44,46-165`, `src/response.rs`; `tests/binary.rs` (5).
**Evidence:** standard output carries only the two response lines (tested for empty input, garbage, another kind, a good request); every refusal goes through `answer_skip`, so a missing or invalid configuration, a malformed line and a rejected spec each end in `failure` with a reason on standard error, never a crash or silence; a run that would start a Job is a `failure`, never a success for work that did not happen; an unknown flag exits 2 before reading input; unknown fields in the broker's line are ignored.

---

## Section A — Invariant verification matrix

| # | Invariant | Enforced / asserted at | Proven by | Status |
| --- | --- | --- | --- | --- |
| I1 | A private repository never runs | `classify.rs:67`, `event.rs:49-51` | `tests/classify.rs:111` (explicit flag) | GAP (missing flag: F1) |
| I2 | A stranger's push or tag never runs | `classify.rs:84-92` | `a_strangers_push_and_tag_never_run` | HOLDS |
| I3 | A stranger's patch runs only with a delegate's label on that exact commit, in the sandbox tier | `classify.rs:95-120` | classify tests (stub approvals) | HOLDS (policy; the source and the revision-author rule: F2) |
| I4 | Who applied a label is read from the patch object | `main.rs:22-30` (a stub that answers nobody) | none | GAP (not built: F2, F11) |
| I5 | The spec cannot select an image outside the operator's digest-pinned list, and cannot widen the Job | `spec.rs:103`, `config.rs:54`, `job.rs` | `tests/spec.rs`, `tests/job.rs` | HOLDS |
| I6 | A job pod has no token, no Secret, no host path, no host namespace; non-root, read-only, capabilities dropped | `job.rs:47-135` | `tests/job.rs` | HOLDS |
| I7 | The sandbox tier has its own namespace, runtime class and no network | `job.rs:52-60,119` | `the_sandbox_has_its_namespace…` | HOLDS (effect depends on manifests not applied: F11) |
| I8 | The repository id and the commit are validated before they reach a path or a command | `source.rs:20-37,62-66,108-110` | `tests/source.rs` | HOLDS |
| I9 | Standard output carries only broker responses | `main.rs:32-44` | `nothing_but_responses_ever_reach_standard_output` | HOLDS |
| I10 | Errors never echo input | none | none | GAP (F6) |
| I11 | Inputs are bounded in size, memory and time | `source.rs:17,94` | `tests/spec.rs` (size, count) | GAP (F3, F4) |
| I12 | The spec of a run is the commit's, never another file | `main.rs:91-96` | none | GAP (F7) |
| I13 | A Job's name identifies its run | `job.rs:41-45` | `names_are_dns_safe_and_short` | GAP (F8; cluster mode not built) |
| I14 | A delegate's tag is verified before a release job is started | none | none | GAP (release lane not built: F11, FU-0255) |

## Section B — Supply-chain, publish-authority & capability matrix

### B.1 Dependency & CVE risk

| Dependency | Pinned | Liveness? | CVE / audit status | Notes |
| --- | --- | --- | --- | --- |
| `serde_yaml_ng` 0.10.0 → `unsafe-libyaml` 0.2.11 | `Cargo.lock` (caret in `Cargo.toml`) | parses every spec; a failure is a skip (closed) | **RUSTSEC-2024-0449**, unmaintained (F5) | untrusted input, unsafe code |
| `serde` 1.0.229, `serde_json` 1.0.154, `thiserror` 2.0.21 | `Cargo.lock` | the broker line, the Job, error text | `cargo deny` advisories: nothing else reported | |
| `git` (system) | from `PATH` | spec and tar; absence is a skip | the node image's | run with an empty environment |
| Radicle, the broker 0.32.1, Kata, Kubernetes | not present | all planned | n/a | exit-register rows 40 to 42 |

### B.2 Publish authority, capabilities & secret custody

No publish path exists (no tag, release workflow, crate or image). CI and release integrity: actions pinned by SHA (holds); least privilege `contents: read` (holds); tag-gated publish (n/a); release gate equals CI (n/a); Dependabot cargo and actions, weekly, grouped (holds);
`cargo deny` or `cargo audit` and MSRV (not met: F5, F9); secrets not echoed (holds, none); real funds N/A; test-only modes: `CI_ADAPTER_CI_YAML` (F7).

### B.AUTH-1 Key and credential inventory

No key or secret is held. The planned ServiceAccount token (Role `ci-adapter` in `ci-jobs` and `ci-sandbox`: Jobs create, get, list, watch, delete; pods get, list, watch; `pods/log` get; `pods/attach` create; no Secrets, nothing cluster-wide, nothing in `ci-release`) is prepared in `rbac.yaml` and not applied. `delete` on Jobs and `attach` on every pod of both namespaces are broader than one run; acceptable because only Job pods live there.

### B.AUTH-2 Client and authorization inventory

| Relation | Who may write it | Effect | Protection |
| --- | --- | --- | --- |
| delegate of a repository | the repository's identity document (Radicle), delivered in the broker's message | trusted tier | the broker; F1, F2 |
| label `ci-approved:<commit>` | author or delegate of a patch (assumed) | one sandboxed run | the applier must be a delegate (not read from the object yet: F2) |
| allowed image | the operator's YAML | what a job may run | digest pin at load |

### B.AUTH-3 Protocol conformance

The broker's adapter protocol (`radicle-ci-broker` 0.32.1: one JSON line in, `triggered` and `finished` lines out, no `error` result) as the adapter guide describes it: pinned by inline JSON in the tests; **not** checked against a real broker line (F1, FU-0253).

### B.IOP, B.CONF, B.DOCS — inventories

**Exit and interoperability (IOP).** The adapter's inputs and outputs are open: JSON lines, Kubernetes manifests, the repository's own `.radicle/ci.yaml`. Exit register: any runner that reads the same file, or GitHub Actions, can replace the broker and adapter (row 41); the format's lack of a specification and version is F10. Self-hosting: not yet possible
(FU-0254). Exit drill (B.IOP-1) not applicable until something runs.
**Configuration (CONF).** B.CONF-1: `CI_ADAPTER_CONFIG` (env, required for any run; unset or unreadable gives a failure answer naming the variable), `CI_ADAPTER_CI_YAML` (env, override: F7), `--print-jobs` (flag), `jobs_namespace` (default `ci-jobs`), `sandbox_namespace` (`ci-sandbox`), `sandbox_runtime_class` (`kata`), `allowed_images` (required, non-empty, each digest-pinned, checked at load), `radicle_home` (optional; absent means a skip), `info_base_url` (unused: F10).
A typo in an optional key falls back to its default, which is the safe tier. B.CONF-2 echo sweep (`grep -n 'format!\|eprintln!\|{e}' src`, 2026-12-10): rejected images, job names, kinds and serde errors are echoed (F6); no URL or credential is configured. B.CONF-3 duplicated literals: the namespaces, `ci-low`, `kata` and the network label are also in `post-bootstrap/_prepared/ci/`;
the manifests' test checks `ci-low` and the label against `job.rs`, not the namespaces or runtime class; the resource class figures are in `spec.rs` doc text and `job.rs` (tested together).
**Documentation (DOCS).** Ledger figures in the front matter; commands run in Scope; the drift is F10.

## Section C — Test-coverage & hermetic/live split

### C.1 Coverage grade — B−

| Dimension | Assessment |
| --- | --- |
| Happy path | covered: a delegate's push renders a Job; the binary answers the broker end to end |
| Error paths | wide for the policy, the spec and the source reader; none for a missing `private`, hostile YAML depth, huge blobs, hostile names in logs |
| Boundary | spec size, job count and name length; the 40/64 digit commit; no timeout or memory bound tested |
| Security-relevant | policy table, label by a stranger, alias spoofing, image allow-list, Job fields, id and commit validation |

Counts (2026-12-10, fresh run): **49 tests pass** (binary 5, classify 14, event 5, job 9, source 7, spec 9); no unit tests in `src/`, no fuzz or property targets, no coverage tool is configured (none run).

### C.2 Hermetic vs. live

| Path | Hermetic? | Where else |
| --- | --- | --- |
| Policy, spec, Job rendering, source reading (real `git`, throwaway repository), the binary | yes | CI |
| The broker's real message shape; the patch object; who applied a label | no (needs `rad` and the broker) | W3.7, FU-0253 |
| Job creation, the source stream, Kata, NetworkPolicies, quotas | no (needs the rebuilt cluster) | W3.7, FU-0254 |
| Probes of this pass (scratch, release binary): missing `private` renders a Job (F1); a 1.8 MB bare repository with a 400 MB spec reached 393 MB resident (F3); 64 KB of nesting 3.6 s, 200 KB over 60 s in a debug build (F4); echoes of a typed value, an unknown kind and an escape sequence (F6); the override used with `radicle_home` set (F7) | yes | not in the repository's tests |

## Section D — Deployment-readiness gates

### pre-localnet
- [x] builds, tests, lints green — 49 tests, clippy, fmt run clean
- [x] no secrets in source — none exist
- [ ] `cargo deny` advisories green, MSRV job — F5, F9
- [ ] no panics or unbounded work on attacker-reachable input — F3, F4 (the one indexing, `job.rs:87`, is guarded by `Config::from_yaml`)

### pre-testnet (the pilot on the rebuilt node)
- [x] `SECURITY.md` present — present, incomplete (F10)
- [ ] a private repository never runs, whatever the message omits — F1
- [ ] the real broker line captured and the tests use it — FU-0253
- [ ] approvals read from the patch object; revision-author and label-removal cases tested — F2, FU-0253
- [ ] cluster mode built behind a fake-runner trait with tests; jobs ordered; unique job names — F8, F11, FU-0253
- [ ] the Radicle node and broker image, the `source` and `ci-*` manifests applied; Kata shows another kernel — FU-0254
- [ ] the negative tests of W3.7 pass (a stranger's patch waits; an approved one runs under Kata with no network and no token; a delegate reaches only the allow-list) — FU-0253, FU-0254
- [ ] image for the adapter signed, attested and deployed by digest (IMG lens) — FU-0254

### pre-mainnet
- [ ] ADR-0017 Accepted after the pilot review; the four cutover criteria of D158 met — FU-0253, FU-0254, FU-0255, FU-0256
- [ ] a Radicle release that fixes the unencrypted transport is deployed — FU-0256
- [ ] release lane: signed tags verified with `git verify-tag`, consensus builds — FU-0255
- [ ] external review of the policy and the Job (informational, ADR-0009) — FU-0018

## Cross-project themes

- **Supply chain & release integrity:** `Cargo.lock`, Dependabot, actions by SHA; no advisory gate and an unmaintained parser (F5); no release exists.
- **Wire-format coupling & conformance vectors:** the broker line and the Radicle objects are unverified against live data (F1, F2); the Job manifest is checked against the workspace manifests by `ci_manifests_test.sh` for two names only.
- **On-chain-truth boundary:** not applicable. **Chain-access layering:** not applicable.
- **Deployment readiness:** Section D. **Versioning:** patch-only until mainnet; no deprecation findings raised.

## Normative requirements (MUST / MUST NOT)

- **RS-M1** no `unsafe` in the crate (holds, not forbidden by lint); no panic on attacker-reachable input (one guarded index; bounds F3, F4). **RS-M4, M5** bound memory, time and every read (not met: F3, F4). **RS-M8** no secret in logs (holds, none exists); shutdown (n/a).
- **AUTH-M5** deny by default and grant only the intersection (holds for the policy and the spec menu; F1, F2 for the inputs). **AUTH-M8** no credential to a job pod (holds, I6). **AUTH-M10** uniform errors, no input in logs (not met: F6).
- **IMG-M5** job pods non-root with a restricted context (holds); **IMG-M1, M6, M7** for the adapter's own image (not applicable until it exists, FU-0254).
- **CONF-M3, M4** validate early; never echo (validation holds; echo F6); **CONF-M7** a documented configuration surface (not met: F10). **DOCS-M3, M6** (not met: F10). **IOP-M3** document and version a format of its own (not met: F10).

## Implementation suggestions (SHOULD / MAY)

- **S1** Make `private` required; capture a real broker line first (F1). **S2** Cap and time-box every `git` child; refuse oversize before reading (F3). **S3** Bound YAML nesting, then choose a maintained parser (F4, F5). **S4** Add `deny.toml` and the MSRV job (F5, F9).
- **S5** Print rules and keys, not values, and strip control characters (F6). **S6** Gate the override behind `--print-jobs` (F7). **S7** Name Jobs from a hash of repository, commit, job and run (F8).
- **S8** Write the `.radicle/ci.yaml` specification with a version (F10). **S9** Put the init container's image in its own digest-pinned configuration entry (FU-0253 progress).

## Open questions (`OQ#`)

- **OQ1** May anyone other than the patch's author add a revision to a patch in Radicle, and is the patch's author the right identity for the trusted tier, or should every revision's author be required to be a delegate (F2)?
- **OQ2** Should a delegate's approval be revocable by removing the label (the run then stops being allowed), and how does the adapter learn the removal (F2)?

## Risks (residual)

- Everything isolating hostile code is outside the crate: Kata, the runtime class, the NetworkPolicies and quotas; none exists on the cluster yet, and a mistake there voids the sandbox tier whatever the adapter renders.
- The unencrypted Radicle node transport (upstream, FU-0256): signed refs prevent forgery but not withholding; GitHub stays the second witness.
- The adapter shares a pod with the node and the broker (ADR-0017): a memory or CPU problem in the adapter can reach them.
- The broker's field names and the patch object's behaviour are taken from documentation, not from a live system, until W3.7.

## Re-verification log

- 2026-12-10 — first pass of the implemented code (0.0.2, `main` `275d6c4`), written for the 2026-12 audit wave. Ran: `cargo test` (49), clippy, fmt, a release build, `cargo deny advisories` (default config), `check-docs.mjs --report`, probes with the release binary.
  Not run: the manifests test, licences and sources, anything live (nothing exists to run against). 15 findings: F2, F8, F11 DEFERRED to FU-0253, FU-0254, FU-0255, FU-0257; F1 RESOLVED (unreleased); F3, F4, F5, F6, F7, F9, F10 OPEN (FU-0272); F12 to F15 Positive.

## Pre-save consistency checklist (this pass)

- [x] Section A statuses match the findings (I1, I4, I10 to I14 GAP beside OPEN or DEFERRED F1, F2, F6, F3, F4, F7, F8, F11). [x] The `**Template:**` line cites the base and every triggered lens at the registry date.
- [x] The four-part closing is in order and the open questions stay open. [x] Section D boxes match the findings they cite. [x] The executive summary matches the dispositions. [x] Counts come from commands run; the rest is marked not run.

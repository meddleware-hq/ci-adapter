//! `ci_adapter`: every decision of the Radicle CI broker adapter, as plain functions.
//!
//! Role: the broker (`cib`) starts the adapter once per CI trigger, writes one line of JSON to its standard input and reads at most two lines from its
//! standard output. Between those, five questions are answered here, each in its own module so each is tested without a cluster:
//!
//! 1. [`event`]: what did the broker send (a push, a tag, a patch) and who asked?
//! 2. [`classify`]: may this run, and in which tier (trusted, or sandboxed after a delegate's approval, or not at all)?
//! 3. [`spec`]: what does the repository's `.radicle/ci.yaml` ask for, and is it allowed (images by digest, resource classes)?
//! 4. [`job`]: what is the hardened Kubernetes `Job` that runs it?
//! 5. [`response`]: what lines go back to the broker?
//! 6. [`approvals`]: who applied a label (read from the patch's operation log)?
//! 7. [`source`]: where do the repository's files come from (the node's storage, read with `git`)?
//! 8. [`cluster`]: how does a run become Jobs on the cluster (create, deliver the source, wait, keep the log), behind a trait with a fake for tests?
//!
//! Main exports: [`event::Request`], [`classify::classify`], [`spec::RunSpec`], [`job::render_job`], [`response::Response`].
//! The rules (D159 in the workspace's decision log): code from a delegate runs in a hardened pod with no secrets; code from anyone else never runs until
//! a delegate approves that exact commit, and then runs only in a sandboxed (VM-grade) pod with no network and no secrets; a private repository never runs.

/// Who applied a label to a patch, read from the patch's operation log with `rad`.
pub mod approvals;
/// Who may run, and in which tier (the trust policy, D159).
pub mod classify;
/// The cluster mode: one run as Jobs on the cluster, behind a trait.
pub mod cluster;
/// The operator's configuration: namespaces, runtime class, the allow-list of images.
pub mod config;
/// The broker's request line and what it means.
pub mod event;
/// The hardened Kubernetes `Job` that carries out a run.
pub mod job;
/// The Kubernetes implementation of the cluster mode (cargo feature `cluster`).
#[cfg(feature = "cluster")]
pub mod kube_runner;
/// Running `git` and `rad` with a bound on their output and their time.
pub mod proc;
/// The lines the adapter answers the broker with.
pub mod response;
/// Reading the run spec and the file tree from the node's Radicle storage.
pub mod source;
/// The repository's `.radicle/ci.yaml`: what to run, checked against the allow-list.
pub mod spec;

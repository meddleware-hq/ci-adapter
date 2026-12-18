//! The Kubernetes implementation of [`JobRunner`] (cargo feature `cluster`).
//!
//! Role: speaks to the cluster's API with the pod's own credentials (the ServiceAccount `ci-adapter`, whose Roles in `ci-jobs` and `ci-sandbox` allow Jobs, pods, their log
//! and `pods/attach`, and nothing else; see `post-bootstrap/_prepared/ci/rbac.yaml` in the workspace). The trait is blocking, so a current-thread runtime lives inside and
//! each step is one `block_on`. Every error is reduced to a [`ClusterError`] sentence: the API's own text can echo what a repository or a pod said, and is never repeated.
//!
//! The source reaches the pod over `pods/attach`: the `source` init container reads its standard input (`stdin: true`, `stdinOnce: true`), the adapter writes the tar that
//! `git archive` prints and closes the stream, and the container's `tar -x` ends. The pod never fetches anything itself.
//!
//! Why attach and not a volume or a fetch: the Job's pod has no network and no credential, so the only way the commit gets in is a stream the adapter itself writes. The
//! stream is bounded by what `git archive` prints for one commit, and the container that reads it runs `tar -x` as an unprivileged user into an `emptyDir`.
//! What is not here: any decision about trust, the Job's hardening or the run's order. Those are `classify`, `job` and `cluster`; this file only carries them out.
//!
//! Failure modes: an unreachable API, a missing permission or a pod that never starts all end as a [`ClusterError`], and `run_jobs` then deletes the Job it made.
//! Liveness assumption: the API server answers within the poll loop's limits; there is no retry here, because a half-delivered source must fail the run, not be repeated.
//!
//! Main exports: [`KubeRunner`].

use crate::cluster::{ClusterError, JobRunner, Outcome};
use k8s_openapi::api::batch::v1::Job;
use k8s_openapi::api::core::v1::Pod;
use kube::api::{Api, AttachParams, DeleteParams, ListParams, LogParams, PostParams};
use kube::{Client, Error as KubeError};
use serde_json::Value;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tokio::runtime::Runtime;

/// How often the cluster is asked while waiting (a Job's pod is created within a second or two; a poll this slow costs the cluster nothing).
const POLL: Duration = Duration::from_secs(1);

/// A client of the cluster the adapter runs in (or the one a `KUBECONFIG` names, for a rehearsal).
pub struct KubeRunner {
    /// The runtime every blocking step runs on.
    rt: Runtime,
    /// The API client.
    client: Client,
}

impl KubeRunner {
    /// Connect with the pod's ServiceAccount (or `KUBECONFIG` outside a pod).
    ///
    /// # Errors
    /// [`ClusterError::Api`] when there is no usable configuration.
    pub fn connect() -> Result<Self, ClusterError> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| ClusterError::Api)?;
        // The client must be built inside the runtime: it starts its connection tasks there.
        let client = rt
            .block_on(Client::try_default())
            .map_err(|_| ClusterError::Api)?;
        Ok(KubeRunner { rt, client })
    }

    /// The Jobs API of a namespace.
    fn jobs(&self, namespace: &str) -> Api<Job> {
        Api::namespaced(self.client.clone(), namespace)
    }

    /// The pods API of a namespace.
    fn pods(&self, namespace: &str) -> Api<Pod> {
        Api::namespaced(self.client.clone(), namespace)
    }

    /// The pod the Job created, if it exists yet (a Job has one pod: it never retries).
    async fn pod_of(pods: &Api<Pod>, job: &str) -> Result<Option<Pod>, ClusterError> {
        // The Job controller labels its pods with the Job's name.
        let list = pods
            .list(&ListParams::default().labels(&format!("job-name={job}")))
            .await
            .map_err(|_| ClusterError::Api)?;
        Ok(list.items.into_iter().next())
    }
}

/// Whether a Kubernetes API error is "already exists" (HTTP 409): the one error that is told apart, because it means another run owns the name and must not be deleted.
fn is_conflict(e: &KubeError) -> bool {
    matches!(e, KubeError::Api(status) if status.code == 409)
}

impl JobRunner for KubeRunner {
    /// Create the Job, mapping the API's "already exists" to the clash error so an existing run is never touched.
    fn create_job(&mut self, namespace: &str, job: &Value) -> Result<(), ClusterError> {
        // The rendered Job is checked against the API's own type before it is sent.
        let typed: Job = serde_json::from_value(job.clone()).map_err(|_| ClusterError::Api)?;
        let api = self.jobs(namespace);
        match self
            .rt
            .block_on(async { api.create(&PostParams::default(), &typed).await })
        {
            Ok(_) => Ok(()),
            Err(e) if is_conflict(&e) => Err(ClusterError::AlreadyExists),
            Err(_) => Err(ClusterError::Api),
        }
    }

    /// Wait until the `source` init container is running and waiting on its standard input, or give up after the limit.
    fn wait_source_ready(
        &mut self,
        namespace: &str,
        job: &str,
        timeout: Duration,
    ) -> Result<String, ClusterError> {
        let pods = self.pods(namespace);
        // One blocking call over an async poll loop: the adapter is a short-lived process with one run, so a current-thread runtime is enough.
        self.rt.block_on(async {
            let start = Instant::now();
            loop {
                // The pod may not exist yet (the Job controller creates it a moment after the Job), which is not an error until the limit.
                if let Some(pod) = Self::pod_of(&pods, job).await? {
                    let name = pod.metadata.name.clone().unwrap_or_default();
                    let state = pod
                        .status
                        .as_ref()
                        .and_then(|s| s.init_container_statuses.as_ref())
                        .and_then(|v| v.iter().find(|c| c.name == "source"))
                        .and_then(|c| c.state.clone());
                    if let Some(state) = state {
                        // Running: it is waiting on its input. Terminated: it ended without it (a bad image, a crash), so there is nothing to attach to.
                        if state.running.is_some() && !name.is_empty() {
                            return Ok(name);
                        }
                        if state.terminated.is_some() {
                            return Err(ClusterError::SourceNotReady);
                        }
                    }
                }
                if start.elapsed() >= timeout {
                    return Err(ClusterError::SourceNotReady);
                }
                tokio::time::sleep(POLL).await;
            }
        })
    }

    /// Attach to the `source` container and copy the archive command's output into its standard input, then close it so `tar` finishes.
    fn stream_source(
        &mut self,
        namespace: &str,
        pod: &str,
        archive: Command,
    ) -> Result<(), ClusterError> {
        let pods = self.pods(namespace);
        self.rt.block_on(async {
            // Standard input only: the init container's output is not wanted and a tty would mangle the bytes.
            let params = AttachParams::default()
                .container("source")
                .stdin(true)
                .stdout(false)
                .stderr(false)
                .tty(false);
            let mut attached = pods
                .attach(pod, &params)
                .await
                .map_err(|_| ClusterError::SourceDelivery)?;
            let mut stdin = attached.stdin().ok_or(ClusterError::SourceDelivery)?;
            // `git archive` runs here, beside the node's storage; its output is the pod's input.
            let mut cmd = tokio::process::Command::from(archive);
            cmd.stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            let mut child = cmd.spawn().map_err(|_| ClusterError::SourceDelivery)?;
            let mut tar = child.stdout.take().ok_or(ClusterError::SourceDelivery)?;
            tokio::io::copy(&mut tar, &mut stdin)
                .await
                .map_err(|_| ClusterError::SourceDelivery)?;
            // Closing the stream is what ends `tar -x` in the pod; it must be done before waiting for either side.
            stdin
                .shutdown()
                .await
                .map_err(|_| ClusterError::SourceDelivery)?;
            drop(stdin);
            // A `git archive` that failed half way gave the pod a truncated tree: the run must not go on.
            let status = child
                .wait()
                .await
                .map_err(|_| ClusterError::SourceDelivery)?;
            if !status.success() {
                return Err(ClusterError::SourceDelivery);
            }
            attached
                .join()
                .await
                .map_err(|_| ClusterError::SourceDelivery)?;
            Ok(())
        })
    }

    /// Poll the Job until it succeeds or fails, or the deadline plus slack passes.
    fn wait_finished(
        &mut self,
        namespace: &str,
        job: &str,
        timeout: Duration,
    ) -> Result<Outcome, ClusterError> {
        let jobs = self.jobs(namespace);
        self.rt.block_on(async {
            let start = Instant::now();
            loop {
                // A read error ends the wait: a cluster that cannot be read must not look like a job still running.
                let current = jobs.get(job).await.map_err(|_| ClusterError::Api)?;
                if let Some(status) = current.status {
                    if status.succeeded.unwrap_or(0) > 0 {
                        return Ok(Outcome::Succeeded);
                    }
                    // A failed Job names the reason in a condition of type Failed: a fixed word of the cluster's (`DeadlineExceeded`, `BackoffLimitExceeded`).
                    let failed = status
                        .conditions
                        .unwrap_or_default()
                        .into_iter()
                        .find(|c| c.type_ == "Failed" && c.status == "True");
                    if let Some(c) = failed {
                        return Ok(Outcome::Failed(
                            c.reason.unwrap_or_else(|| "Failed".to_string()),
                        ));
                    }
                }
                // The Job's own deadline normally ends it first; this limit is the adapter's backstop when the cluster stops reporting.
                if start.elapsed() >= timeout {
                    return Err(ClusterError::TimedOut);
                }
                tokio::time::sleep(POLL).await;
            }
        })
    }

    /// Read the Job pod's logs (the job container, then the source container), cut at the byte limit.
    fn logs(
        &mut self,
        namespace: &str,
        job: &str,
        max_bytes: usize,
    ) -> Result<String, ClusterError> {
        let pods = self.pods(namespace);
        self.rt.block_on(async {
            // The log is untrusted text: it is only bounded here (limit_bytes) and kept, never interpreted.
            let pod = Self::pod_of(&pods, job)
                .await?
                .and_then(|p| p.metadata.name)
                .ok_or(ClusterError::Api)?;
            // The job container's log; when it never started (the source container failed), that container's log instead.
            for container in ["job", "source"] {
                let params = LogParams {
                    container: Some(container.to_string()),
                    limit_bytes: i64::try_from(max_bytes).ok(),
                    ..LogParams::default()
                };
                if let Ok(text) = pods.logs(&pod, &params).await {
                    return Ok(text);
                }
            }
            Err(ClusterError::Api)
        })
    }

    /// Delete the Job in the background (its pod goes with it), used after a broken step and never on a name clash.
    fn delete_job(&mut self, namespace: &str, job: &str) -> Result<(), ClusterError> {
        // The same namespaced client as the create call, so a Job is deleted where it was made.
        let api = self.jobs(namespace);
        // Background propagation removes the pod too, without waiting for it.
        self.rt
            .block_on(async { api.delete(job, &DeleteParams::background()).await })
            .map(|_| ())
            .map_err(|_| ClusterError::Api)
    }
}

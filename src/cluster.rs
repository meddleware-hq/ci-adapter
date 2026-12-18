//! The cluster mode: how one run becomes Jobs on the cluster, as a sequence of small steps behind a trait.
//!
//! Role: [`run_jobs`] is the whole orchestration (create the Job, wait for the `source` container to wait on its input, stream `git archive <commit>` into it,
//! wait for the Job to end, keep its log, answer the broker) written against [`JobRunner`], so every branch of it is tested with a fake and no cluster. The
//! Kubernetes implementation of the trait is [`crate::kube_runner`] (cargo feature `cluster`); nothing here knows about Kubernetes' client library.
//!
//! What the broker sees: exactly one `triggered` line (the run id is `ci-<commit prefix>`), then exactly one `finished` line, whatever happens in between.
//! Errors are fixed sentences ([`ClusterError`]): a cluster's error text can carry the repository's or the pod's own words, and none of that is repeated.
//! A job's log is untrusted text; it is written to a file under the configured log directory and never to standard output.
//!
//! Main exports: [`run_jobs`], [`JobRunner`], [`Outcome`], [`ClusterError`].

use crate::config::Config;
use crate::job::{JobContext, job_name, render_job};
use crate::response::{Response, printable};
use crate::source::archive_command;
use crate::spec::RunSpec;
use serde_json::Value;
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// The longest the `source` container may take to start waiting for its input (an image pull included).
pub const SOURCE_READY_TIMEOUT: Duration = Duration::from_secs(300);
/// Slack added to a Job's own deadline when waiting for it: the cluster enforces the deadline, this only guards against a cluster that never answers.
pub const FINISH_SLACK: Duration = Duration::from_secs(180);
/// The most of a job's log that is kept (1 MiB): a job that prints without end must not fill the disk.
pub const MAX_LOG_BYTES: usize = 1 << 20;

/// How a Job ended on the cluster.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The job's container exited with status 0.
    Succeeded,
    /// The Job failed; the text is the cluster's fixed reason (`DeadlineExceeded`, `BackoffLimitExceeded`), never the job's output.
    Failed(String),
}

/// A step that did not work, as a sentence that repeats nothing from the cluster or the repository.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ClusterError {
    /// A Job of this name exists already (a retried trigger within the ten minutes the cluster keeps a finished Job).
    #[error("a job with this name already exists; it is removed ten minutes after it finishes")]
    AlreadyExists,
    /// The cluster refused or could not be reached.
    #[error("the cluster did not accept the request")]
    Api,
    /// The `source` container did not start waiting for the source in time, or ended first.
    #[error("the source container did not become ready")]
    SourceNotReady,
    /// Writing the archive into the pod failed (the pod ended, the stream broke, or `git archive` failed).
    #[error("the source could not be delivered to the pod")]
    SourceDelivery,
    /// The Job did not end within its deadline plus the slack.
    #[error("the job did not finish in time")]
    TimedOut,
}

/// The steps the orchestration needs from a cluster. Every method is blocking; an implementation may run an async client inside.
pub trait JobRunner {
    /// Create the Job (`batch/v1`, as rendered by [`render_job`]) in `namespace`.
    ///
    /// # Errors
    /// [`ClusterError::AlreadyExists`] for a name clash, [`ClusterError::Api`] for anything else.
    fn create_job(&mut self, namespace: &str, job: &Value) -> Result<(), ClusterError>;

    /// Wait until the Job's pod has its `source` init container running (waiting on standard input) and return the pod's name.
    ///
    /// # Errors
    /// [`ClusterError::SourceNotReady`] when it does not happen within `timeout` or the container ends first.
    fn wait_source_ready(
        &mut self,
        namespace: &str,
        job: &str,
        timeout: Duration,
    ) -> Result<String, ClusterError>;

    /// Attach to the `source` container of `pod`, write the standard output of `archive` to its standard input, and close it.
    ///
    /// # Errors
    /// [`ClusterError::SourceDelivery`] when the stream cannot be completed.
    fn stream_source(
        &mut self,
        namespace: &str,
        pod: &str,
        archive: Command,
    ) -> Result<(), ClusterError>;

    /// Wait for the Job to succeed or fail.
    ///
    /// # Errors
    /// [`ClusterError::TimedOut`] when neither happens within `timeout`, [`ClusterError::Api`] when the cluster cannot be asked.
    fn wait_finished(
        &mut self,
        namespace: &str,
        job: &str,
        timeout: Duration,
    ) -> Result<Outcome, ClusterError>;

    /// The log of the Job's pod (the job container, or the source container when the job never started), at most `max_bytes` of it.
    ///
    /// # Errors
    /// [`ClusterError::Api`] when it cannot be read.
    fn logs(
        &mut self,
        namespace: &str,
        job: &str,
        max_bytes: usize,
    ) -> Result<String, ClusterError>;

    /// Delete the Job and its pods now (used when a step fails before the Job ends on its own).
    ///
    /// # Errors
    /// [`ClusterError::Api`] when the cluster does not accept the deletion.
    fn delete_job(&mut self, namespace: &str, job: &str) -> Result<(), ClusterError>;
}

/// The run id the broker records: one per commit, whatever the number of jobs in it.
pub fn run_id(commit: &str) -> String {
    let short: String = commit.chars().take(10).collect();
    format!("ci-{short}")
}

/// Where a job's log goes: `<log_dir>/<job name>.log`, written whole. The name is a DNS label made by [`job_name`] from validated parts.
fn write_log(config: &Config, name: &str, text: &str) {
    let Some(dir) = config.log_dir.as_deref() else {
        return;
    };
    // A log that cannot be written is reported on standard error and never changes the run's result.
    if let Err(e) = std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(Path::new(dir).join(format!("{name}.log")), text))
    {
        eprintln!("ci-adapter: cannot write the log of {name}: {}", e.kind());
    }
}

/// One job of the run: create it, deliver the source, wait, keep the log. `Ok(true)` when it succeeded, `Ok(false)` when it failed, `Err` when a step broke.
fn run_one<R: JobRunner>(
    runner: &mut R,
    ctx: &JobContext<'_>,
    job: &crate::spec::JobSpec,
    archive: Command,
    namespace: &str,
) -> Result<bool, ClusterError> {
    let rendered = render_job(ctx, job);
    let name = job_name(ctx.commit, &job.name);
    // A name clash must not delete the other run's Job: nothing was created, so there is nothing of ours to clean up.
    runner.create_job(namespace, &rendered)?;
    // From here on a broken step leaves a Job behind that nobody follows, so it is deleted.
    let followed = (|| {
        let pod = runner.wait_source_ready(namespace, &name, SOURCE_READY_TIMEOUT)?;
        runner.stream_source(namespace, &pod, archive)?;
        // The cluster enforces the Job's own deadline; waiting a little longer only covers a cluster that never answers.
        let deadline = Duration::from_secs(crate::job::deadline_seconds(job.resources));
        runner.wait_finished(namespace, &name, deadline + FINISH_SLACK)
    })();
    match followed {
        Ok(outcome) => {
            // The log is kept for a success and a failure alike, and a missing log is not a failed run.
            match runner.logs(namespace, &name, MAX_LOG_BYTES) {
                Ok(text) => write_log(ctx.config, &name, &text),
                Err(e) => eprintln!("ci-adapter: no log for {name}: {e}"),
            }
            if let Outcome::Failed(reason) = &outcome {
                eprintln!("ci-adapter: job {name} failed: {}", printable(reason));
            }
            Ok(outcome == Outcome::Succeeded)
        }
        Err(e) => {
            // Best effort: a Job that cannot be deleted still ends by its own deadline and is removed by its time-to-live.
            let _ = runner.delete_job(namespace, &name);
            Err(e)
        }
    }
}

/// Run every job of `spec` on the cluster, one after the other, and answer the broker on `out`: one `triggered` line, then one `finished` line.
///
/// The first job that fails or breaks ends the run (the later jobs do not start). `repo` is the bare repository in the Radicle storage the archive is read from.
/// Returns whether the run succeeded.
pub fn run_jobs<R: JobRunner>(
    runner: &mut R,
    ctx: &JobContext<'_>,
    spec: &RunSpec,
    repo: &Path,
    out: &mut impl Write,
) -> bool {
    // The archive command is checked before anything is created: a bad commit id must not leave a Job waiting for input.
    let first_archive = archive_command(repo, ctx.commit);
    if let Err(e) = &first_archive {
        eprintln!("ci-adapter: not run: {}", printable(e));
        let _ = out.write_all(Response::triggered("skipped", None).to_line().as_bytes());
        let _ = out.write_all(Response::finished(false).to_line().as_bytes());
        return false;
    }
    let info_url = ctx
        .config
        .info_base_url
        .as_ref()
        .map(|base| format!("{}/{}", base.trim_end_matches('/'), run_id(ctx.commit)));
    let _ = out.write_all(
        Response::triggered(&run_id(ctx.commit), info_url)
            .to_line()
            .as_bytes(),
    );
    let _ = out.flush();
    let namespace = if ctx.tier == crate::classify::Tier::Sandboxed {
        &ctx.config.sandbox_namespace
    } else {
        &ctx.config.jobs_namespace
    };
    let mut ok = true;
    for job in &spec.jobs {
        // One archive per job: a pipe is read once. The command was validated above, so building it again cannot fail.
        let Ok(archive) = archive_command(repo, ctx.commit) else {
            ok = false;
            break;
        };
        match run_one(runner, ctx, job, archive, namespace) {
            Ok(true) => {}
            Ok(false) => {
                ok = false;
                break;
            }
            Err(e) => {
                eprintln!("ci-adapter: job {} did not run: {e}", job.name);
                ok = false;
                break;
            }
        }
    }
    let _ = out.write_all(Response::finished(ok).to_line().as_bytes());
    let _ = out.flush();
    ok
}

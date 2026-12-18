//! The adapter binary: the broker starts it once per trigger.
//!
//! Role: read the broker's one line from standard input, decide (classify, read `.radicle/ci.yaml`, render the Jobs) and answer with `triggered` and
//! `finished` lines on standard output (the spec is read from the node's storage when the configuration names `radicle_home`); everything else goes to standard error. With `--print-jobs` it prints the Jobs it would create instead of answering
//! the broker (for review and for the tests of the manifests). Creating Jobs on a cluster, attaching the source stream and following the pods is the
//! cluster mode (`cluster.rs`, with the Kubernetes client in `kube_runner.rs` behind the cargo feature `cluster`); a build without it finishes a run that would start a Job as a failure that says so.
//!
//! Environment: `CI_ADAPTER_CONFIG` (path of the operator's YAML), `CI_ADAPTER_CI_YAML` (path of a `.radicle/ci.yaml` to use instead of reading the commit; honoured only
//! with `--print-jobs`). Exit codes: 0 after answering the broker (a failed run is a `finished: failure` line, not an exit code); 2 for a misuse of the command line.

use ci_adapter::approvals::RadApprovals;
use ci_adapter::classify::{Approvals, Decision, Lane, classify};
use ci_adapter::config::Config;
use ci_adapter::event::Request;
use ci_adapter::job::{JobContext, render_job};
use ci_adapter::response::{Response, printable};
use ci_adapter::source;
use ci_adapter::spec::RunSpec;
use std::io::{Read, Write};
use std::path::Path;

/// The approvals source when no Radicle home is configured: no label counts, so no stranger's patch runs.
struct NoApprovals;

impl Approvals for NoApprovals {
    /// Nobody has approved anything, so every stranger's patch waits.
    fn label_appliers(&self, _patch_id: &str, _label: &str) -> Vec<String> {
        Vec::new()
    }
}

/// Answer the broker with a skipped run: a `triggered` line and a `finished: failure` line, the reason on standard error (and so in the broker's log).
fn answer_skip(out: &mut impl Write, reason: &str) {
    eprintln!("ci-adapter: not run: {}", printable(reason));
    let _ = out.write_all(Response::triggered("skipped", None).to_line().as_bytes());
    let _ = out.write_all(Response::finished(false).to_line().as_bytes());
}

/// Answer the broker with a run that needs no job: `triggered`, then `finished` as `ok` says, the note on standard error.
fn answer_done(out: &mut impl Write, ok: bool, note: &str) {
    eprintln!("ci-adapter: {}", printable(note));
    let _ = out.write_all(Response::triggered("none", None).to_line().as_bytes());
    let _ = out.write_all(Response::finished(ok).to_line().as_bytes());
}

/// Read one request, decide, and answer the broker; nothing but responses ever reaches standard output.
fn main() {
    // Everything below reads like the broker's own steps: configuration, request, decision, spec, Job.
    // The only flag is `--print-jobs`; anything else is a mistake by whoever configured the broker, so it stops before reading anything.
    let args: Vec<String> = std::env::args().skip(1).collect();
    let print_jobs = match args.as_slice() {
        [] => false,
        [a] if a == "--print-jobs" => true,
        _ => {
            eprintln!(
                "usage: ci-adapter [--print-jobs]   (reads the broker's request line on standard input)"
            );
            std::process::exit(2);
        }
    };
    // The broker sends exactly one line; reading to the end also covers a broker that forgets the newline.
    let mut line = String::new();
    // One request is a few kilobytes; a megabyte is a bound no real request reaches.
    let _ = std::io::stdin().take(1 << 20).read_to_string(&mut line);
    let mut out = std::io::stdout();
    // Without a readable, valid configuration there is no allow-list, so nothing may run: answer with a failure, never a crash.
    let config_path = std::env::var("CI_ADAPTER_CONFIG").unwrap_or_default();
    let config = match std::fs::read_to_string(&config_path)
        .map_err(|e| format!("cannot read CI_ADAPTER_CONFIG: {e}"))
        .and_then(|t| Config::from_yaml(&t))
    {
        Ok(c) => c,
        Err(e) => return answer_skip(&mut out, &e),
    };
    // A line that is not a trigger request is reported as malformed, without repeating it (it may hold data).
    let request = match Request::parse(line.trim()) {
        Ok(r) => r,
        Err(e) => return answer_skip(&mut out, &e.to_string()),
    };
    // The trust policy (D159) decides before anything else is read or rendered.
    // The approvals source: the node's patch operation log when a Radicle home is configured, otherwise nobody approves anything.
    let rad_approvals = config.radicle_home.as_ref().map(|home| RadApprovals {
        rad: config.rad_path.clone().into(),
        home: home.into(),
        rid: request.repository.id.clone(),
    });
    let approvals: &dyn Approvals = match &rad_approvals {
        Some(a) => a,
        None => &NoApprovals,
    };
    let (tier, lane, commit) = match classify(&request, approvals) {
        Decision::Run { tier, lane, commit } => (tier, lane, commit),
        Decision::Skip(reason) => return answer_skip(&mut out, &reason),
    };
    // A delegate's tag is for the release lane (ADR-0017), which has its own, credentialed job; the adapter starts nothing for it.
    if lane == Lane::Release {
        return answer_skip(
            &mut out,
            "a delegate's tag belongs to the release lane, which this adapter does not run",
        );
    }
    // The run spec comes from the repository, which is the untrusted part: it is parsed only after the decision, and only against the allow-list.
    // The override is a review aid: it is honoured only with `--print-jobs`, never in a run the broker started (audit F7).
    let override_spec = if print_jobs {
        std::env::var("CI_ADAPTER_CI_YAML").ok()
    } else {
        None
    };
    let spec_text = match override_spec.map(std::fs::read_to_string) {
        // A file named in the environment stands in for the commit's (for `--print-jobs` and the tests).
        Some(Ok(t)) => t,
        _ => match &config.radicle_home {
            // The normal path: read `.radicle/ci.yaml` at the commit from the node's storage.
            Some(home) => match source::storage_path(Path::new(home), &request.repository.id)
                .and_then(|repo| source::read_ci_yaml(&repo, &commit))
            {
                Ok(Some(t)) => t,
                // The commit defines no CI: nothing to run is a success, not a failure.
                Ok(None) => {
                    return answer_done(
                        &mut out,
                        true,
                        "no .radicle/ci.yaml at this commit: nothing to run",
                    );
                }
                Err(e) => return answer_skip(&mut out, &e),
            },
            None => {
                return answer_skip(
                    &mut out,
                    "radicle_home is not set in the adapter configuration, so .radicle/ci.yaml cannot be read",
                );
            }
        },
    };
    // Parsing refuses an image outside the allow-list, a tag in place of a digest, hostile names and oversized files before any Job exists.
    // (`return answer_skip(..)` below is the one way out of every refusal, so the broker always gets its two lines.)
    let spec = match RunSpec::parse(&spec_text, &config.allowed_images) {
        Ok(s) => s,
        Err(e) => return answer_skip(&mut out, &e),
    };
    // Everything the renderer needs besides the job: tier, repository id, commit and the operator's settings.
    let ctx = JobContext {
        tier,
        rid: &request.repository.id,
        commit: &commit,
        config: &config,
    };
    // Review mode: print each Job as pretty JSON on standard output and stop, answering nobody.
    if print_jobs {
        for job in &spec.jobs {
            println!(
                "{}",
                serde_json::to_string_pretty(&render_job(&ctx, job)).expect("a Job serialises")
            );
        }
        return;
    }
    // The cluster mode runs the Jobs and answers the broker itself; without the `cluster` feature the run cannot start and says so.
    start_run(&ctx, &spec, &config, &mut out);
}

/// Run the Jobs of `spec` on the cluster and answer the broker (the build with the `cluster` feature).
#[cfg(feature = "cluster")]
fn start_run(ctx: &JobContext<'_>, spec: &RunSpec, config: &Config, out: &mut impl Write) {
    // The archive is read from the node's storage, so a run without a Radicle home cannot deliver its source (the spec was read from there too).
    let repo = match config
        .radicle_home
        .as_deref()
        .map(|home| source::storage_path(Path::new(home), ctx.rid))
    {
        Some(Ok(p)) => p,
        _ => return answer_skip(out, "the repository's storage cannot be found"),
    };
    // The pod's own credentials; a cluster that cannot be reached is a failed run, never a success.
    let mut runner = match ci_adapter::kube_runner::KubeRunner::connect() {
        Ok(r) => r,
        Err(e) => return answer_skip(out, &e.to_string()),
    };
    // run_jobs prints the one `triggered` and the one `finished` line itself, so nothing else is written here.
    // Its log of each job goes to `log_dir`, never to standard output (the broker reads that).
    ci_adapter::cluster::run_jobs(&mut runner, ctx, spec, &repo, out);
}

/// Without the `cluster` feature nothing can start a Job: say what would have run, on standard error only, and fail the run so the broker never sees a success for work that did not happen.
#[cfg(not(feature = "cluster"))]
fn start_run(ctx: &JobContext<'_>, spec: &RunSpec, _config: &Config, out: &mut impl Write) {
    // Local to this build: the cluster build does not need either, and an unused import would fail clippy.
    use ci_adapter::classify::Tier;
    use ci_adapter::job::job_name;
    // The first job's name is what an operator would look for on the cluster if the run had started.
    let first = spec
        .jobs
        .first()
        .map(|j| job_name(ctx.commit, &j.name))
        .unwrap_or_default();
    // Named for the log line only; the tier itself was fixed by the trust policy above.
    let tier_name = if ctx.tier == Tier::Sandboxed {
        "sandboxed"
    } else {
        "trusted"
    };
    eprintln!(
        "ci-adapter: would start {} job(s) in the {tier_name} tier, first {first}: this build has no cluster mode (cargo feature `cluster`)",
        spec.jobs.len()
    );
    answer_skip(
        out,
        "this build of the adapter cannot create Jobs (built without the cluster feature)",
    );
}

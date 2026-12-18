//! The cluster mode's orchestration, step by step, against a fake cluster: the order of the calls, what the broker is told, what is cleaned up after a broken step,
//! and that a job's output never reaches standard output. The Kubernetes implementation of the same trait is exercised on a real cluster (`tests/rehearsal.rs`).

use ci_adapter::classify::Tier;
use ci_adapter::cluster::{ClusterError, JobRunner, Outcome, run_id, run_jobs};
use ci_adapter::config::Config;
use ci_adapter::job::{JobContext, job_name};
use ci_adapter::spec::{JobSpec, Network, Resources, RunSpec};
use serde_json::Value;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// An allowed image.
const IMAGE: &str = "registry.example/ci/node@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
/// A commit id.
const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

/// What the fake does at each step; every field defaults to the happy path.
struct Fake {
    /// The calls in order, as short words with the names they carried.
    calls: Vec<String>,
    /// The result of `create_job` for the first job (later ones succeed).
    create: Result<(), ClusterError>,
    /// The result of `wait_source_ready`.
    ready: Result<String, ClusterError>,
    /// The result of `stream_source`.
    stream: Result<(), ClusterError>,
    /// The outcomes `wait_finished` gives, one per job in order (the last repeats).
    outcomes: Vec<Result<Outcome, ClusterError>>,
    /// The log text.
    log: Result<String, ClusterError>,
    /// The namespaces the Jobs were created in.
    namespaces: Vec<String>,
}

impl Fake {
    /// A cluster where everything works and the job succeeds.
    fn ok() -> Self {
        Fake {
            calls: vec![],
            create: Ok(()),
            ready: Ok("pod-1".into()),
            stream: Ok(()),
            outcomes: vec![Ok(Outcome::Succeeded)],
            log: Ok("job output\n".into()),
            namespaces: vec![],
        }
    }
}

impl JobRunner for Fake {
    /// The fake: records the call, then answers as the test scripted. Create the Job, mapping the API's "already exists" to the clash error so an existing run is never touched.
    fn create_job(&mut self, namespace: &str, job: &Value) -> Result<(), ClusterError> {
        let name = job["metadata"]["name"].as_str().unwrap_or("?").to_string();
        self.calls.push(format!("create {name}"));
        self.namespaces.push(namespace.to_string());
        // The Job the fake receives is the rendered one, in the namespace the tier names.
        assert_eq!(job["metadata"]["namespace"], namespace);
        if self.calls.len() == 1 {
            self.create.clone()
        } else {
            Ok(())
        }
    }
    /// The fake: records the call, then answers as the test scripted. Wait until the `source` init container is running and waiting on its standard input, or give up after the limit.
    fn wait_source_ready(
        &mut self,
        _ns: &str,
        job: &str,
        timeout: Duration,
    ) -> Result<String, ClusterError> {
        assert!(
            timeout >= Duration::from_secs(60),
            "the source container gets time to pull its image"
        );
        self.calls.push(format!("ready {job}"));
        self.ready.clone()
    }
    /// The fake: records the call, then answers as the test scripted. Attach to the `source` container and copy the archive command's output into its standard input, then close it so `tar` finishes.
    fn stream_source(
        &mut self,
        _ns: &str,
        pod: &str,
        archive: Command,
    ) -> Result<(), ClusterError> {
        // The archive is `git archive --format=tar <commit>` and nothing else.
        let args: Vec<String> = archive
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(archive.get_program(), "git");
        assert!(
            args.windows(3)
                .any(|w| w == ["archive", "--format=tar", COMMIT]),
            "{args:?}"
        );
        self.calls.push(format!("stream {pod}"));
        self.stream.clone()
    }
    /// The fake: records the call, then answers as the test scripted. Poll the Job until it succeeds or fails, or the deadline plus slack passes.
    fn wait_finished(
        &mut self,
        _ns: &str,
        job: &str,
        timeout: Duration,
    ) -> Result<Outcome, ClusterError> {
        // The wait is the Job's own deadline plus slack, so the cluster's deadline ends it first.
        assert!(timeout > Duration::from_secs(30 * 60));
        self.calls.push(format!("wait {job}"));
        let n = self.calls.iter().filter(|c| c.starts_with("wait ")).count();
        self.outcomes[(n - 1).min(self.outcomes.len() - 1)].clone()
    }
    /// The fake: records the call, then answers as the test scripted. Read the Job pod's logs (the job container, then the source container), cut at the byte limit.
    fn logs(&mut self, _ns: &str, job: &str, _max: usize) -> Result<String, ClusterError> {
        self.calls.push(format!("logs {job}"));
        self.log.clone()
    }
    /// The fake: records the delete so a test can prove a broken step cleaned up and a clash did not.
    fn delete_job(&mut self, _ns: &str, job: &str) -> Result<(), ClusterError> {
        self.calls.push(format!("delete {job}"));
        Ok(())
    }
}

/// The operator's configuration, with a log directory when `log_dir` is given.
fn config(log_dir: Option<&Path>, info: Option<&str>) -> Config {
    let mut y = format!("allowed_images: [\"{IMAGE}\"]\n");
    if let Some(d) = log_dir {
        y.push_str(&format!("log_dir: \"{}\"\n", d.display()));
    }
    if let Some(i) = info {
        y.push_str(&format!("info_base_url: \"{i}\"\n"));
    }
    Config::from_yaml(&y).unwrap()
}

/// A run of the named jobs.
fn spec(names: &[&str]) -> RunSpec {
    RunSpec {
        version: 1,
        jobs: names
            .iter()
            .map(|n| JobSpec {
                name: (*n).into(),
                image: IMAGE.into(),
                run: vec!["true".into()],
                resources: Resources::Small,
                needs_network: Network::None,
            })
            .collect(),
    }
}

/// Run the orchestration; returns the result, the two lines the broker would read and the fake.
fn go(mut fake: Fake, tier: Tier, names: &[&str], cfg: &Config) -> (bool, Vec<Value>, Fake) {
    let ctx = JobContext {
        tier,
        rid: "rad:z3test",
        commit: COMMIT,
        config: cfg,
    };
    let mut out: Vec<u8> = Vec::new();
    let ok = run_jobs(
        &mut fake,
        &ctx,
        &spec(names),
        Path::new("/nonexistent/repo.git"),
        &mut out,
    );
    let lines = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    (ok, lines, fake)
}

/// A job that works: the steps happen in order, the broker reads `triggered` then `finished: success`.
#[test]
fn a_job_that_works_goes_create_ready_stream_wait_logs() {
    let cfg = config(None, Some("https://source.example/ci/"));
    let (ok, lines, fake) = go(Fake::ok(), Tier::Trusted, &["test"], &cfg);
    let name = job_name(COMMIT, "test");
    assert!(ok);
    assert_eq!(
        fake.calls,
        [
            format!("create {name}"),
            format!("ready {name}"),
            "stream pod-1".into(),
            format!("wait {name}"),
            format!("logs {name}")
        ]
    );
    assert_eq!(
        lines.len(),
        2,
        "exactly two lines for the broker: {lines:?}"
    );
    assert_eq!(lines[0]["response"], "triggered");
    assert_eq!(lines[0]["run_id"]["id"], run_id(COMMIT));
    // The page address has one slash between the base and the run id however the operator wrote the base.
    assert_eq!(
        lines[0]["info_url"],
        format!("https://source.example/ci/{}", run_id(COMMIT))
    );
    assert_eq!(
        lines[1],
        serde_json::json!({ "response": "finished", "result": "success" })
    );
}

/// The tier chooses the namespace: a delegate's job in `ci-jobs`, an approved stranger's in `ci-sandbox`.
#[test]
fn the_tier_chooses_the_namespace() {
    let cfg = config(None, None);
    assert_eq!(
        go(Fake::ok(), Tier::Trusted, &["a"], &cfg).2.namespaces,
        ["ci-jobs"]
    );
    assert_eq!(
        go(Fake::ok(), Tier::Sandboxed, &["a"], &cfg).2.namespaces,
        ["ci-sandbox"]
    );
}

/// A job that fails is a failed run, its log is kept, and the later jobs never start.
#[test]
fn a_failing_job_fails_the_run_and_stops_the_rest() {
    let mut fake = Fake::ok();
    fake.outcomes = vec![Ok(Outcome::Failed("DeadlineExceeded".into()))];
    let (ok, lines, fake) = go(fake, Tier::Trusted, &["one", "two"], &config(None, None));
    assert!(!ok);
    assert_eq!(lines[1]["result"], "failure");
    assert!(
        fake.calls.iter().any(|c| c.starts_with("logs ")),
        "the log of a failed job is kept"
    );
    assert!(
        !fake.calls.iter().any(|c| c.contains("-two")),
        "the second job did not start: {:?}",
        fake.calls
    );
    assert!(
        !fake.calls.iter().any(|c| c.starts_with("delete ")),
        "a job that ended on its own is not deleted"
    );
}

/// Jobs run one after the other and the run succeeds when all do.
#[test]
fn jobs_run_in_order_and_the_run_succeeds_when_all_do() {
    let (ok, lines, fake) = go(
        Fake::ok(),
        Tier::Trusted,
        &["lint", "test"],
        &config(None, None),
    );
    assert!(ok);
    let creates: Vec<&String> = fake
        .calls
        .iter()
        .filter(|c| c.starts_with("create "))
        .collect();
    assert_eq!(
        creates,
        [
            &format!("create {}", job_name(COMMIT, "lint")),
            &format!("create {}", job_name(COMMIT, "test"))
        ]
    );
    // One `triggered` and one `finished` for the whole run, not one pair per job.
    assert_eq!(lines.len(), 2);
}

/// A name clash leaves the other run's Job alone: nothing of ours exists, so nothing is deleted.
#[test]
fn a_name_clash_deletes_nothing_and_fails_the_run() {
    let mut fake = Fake::ok();
    fake.create = Err(ClusterError::AlreadyExists);
    let (ok, lines, fake) = go(fake, Tier::Trusted, &["test"], &config(None, None));
    assert!(!ok);
    assert_eq!(fake.calls.len(), 1, "{:?}", fake.calls);
    assert_eq!(lines[1]["result"], "failure");
}

/// A step that breaks after the Job was created deletes it, so no pod waits for input forever.
#[test]
fn a_broken_step_deletes_the_job() {
    for (ready, stream, expect) in [
        (Err(ClusterError::SourceNotReady), Ok(()), "ready"),
        (
            Ok("pod-1".to_string()),
            Err(ClusterError::SourceDelivery),
            "stream",
        ),
    ] {
        let mut fake = Fake::ok();
        fake.ready = ready;
        fake.stream = stream;
        let (ok, _, fake) = go(fake, Tier::Trusted, &["test"], &config(None, None));
        assert!(!ok, "{expect}");
        assert!(
            fake.calls.last().unwrap().starts_with("delete "),
            "{expect}: {:?}",
            fake.calls
        );
        // The Job never ran, so there is no log to keep.
        assert!(
            !fake.calls.iter().any(|c| c.starts_with("logs ")),
            "{expect}"
        );
    }
    // A timeout while waiting for the end is the same: the Job is deleted.
    let mut fake = Fake::ok();
    fake.outcomes = vec![Err(ClusterError::TimedOut)];
    let (ok, _, fake) = go(fake, Tier::Trusted, &["test"], &config(None, None));
    assert!(!ok);
    assert!(fake.calls.last().unwrap().starts_with("delete "));
}

/// A log that cannot be read does not change the result of a job that succeeded.
#[test]
fn a_missing_log_does_not_fail_a_good_run() {
    let mut fake = Fake::ok();
    fake.log = Err(ClusterError::Api);
    assert!(go(fake, Tier::Trusted, &["test"], &config(None, None)).0);
}

/// The log goes to `<log_dir>/<job name>.log`; it never reaches standard output, which carries the broker's two lines only.
#[test]
fn the_log_is_written_to_the_log_directory_only() {
    let dir = std::env::temp_dir().join(format!("ci-adapter-logs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut fake = Fake::ok();
    fake.log = Ok("SECRET-LOOKING OUTPUT\n".into());
    let (_, lines, _) = go(fake, Tier::Trusted, &["test"], &config(Some(&dir), None));
    let written =
        std::fs::read_to_string(dir.join(format!("{}.log", job_name(COMMIT, "test")))).unwrap();
    assert_eq!(written, "SECRET-LOOKING OUTPUT\n");
    assert!(!serde_json::to_string(&lines).unwrap().contains("SECRET"));
    std::fs::remove_dir_all(dir).unwrap();
}

/// A bad commit id stops before anything is created: the broker still gets its two lines.
#[test]
fn a_bad_commit_creates_nothing() {
    let cfg = config(None, None);
    let ctx = JobContext {
        tier: Tier::Trusted,
        rid: "rad:z3test",
        commit: "not-a-commit",
        config: &cfg,
    };
    let mut fake = Fake::ok();
    let mut out: Vec<u8> = Vec::new();
    assert!(!run_jobs(
        &mut fake,
        &ctx,
        &spec(&["test"]),
        Path::new("/nonexistent"),
        &mut out
    ));
    assert!(fake.calls.is_empty());
    assert_eq!(String::from_utf8(out).unwrap().lines().count(), 2);
}

/// Errors are fixed sentences: none carries text from the cluster.
#[test]
fn error_sentences_are_fixed() {
    for e in [
        ClusterError::AlreadyExists,
        ClusterError::Api,
        ClusterError::SourceNotReady,
        ClusterError::SourceDelivery,
        ClusterError::TimedOut,
    ] {
        let s = e.to_string();
        assert!(!s.is_empty() && s.len() < 100, "{s}");
    }
}

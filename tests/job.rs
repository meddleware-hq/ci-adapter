//! The hardening of every Job the adapter renders, field by field. A Job that loses one of these is a finding, so each is its own assertion.

use ci_adapter::classify::Tier;
use ci_adapter::config::Config;
use ci_adapter::job::{JobContext, job_name, render_job};
use ci_adapter::spec::{JobSpec, Network, Resources};
use serde_json::Value;

/// An allowed image.
const IMAGE: &str = "registry.example/ci/node@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// The operator's configuration of the tests.
fn config() -> Config {
    Config::from_yaml(&format!("allowed_images: [\"{IMAGE}\"]\n")).unwrap()
}

/// A job asking for the mirrors, which the sandbox must ignore.
fn job(res: Resources, net: Network) -> JobSpec {
    JobSpec {
        name: "test".into(),
        image: IMAGE.into(),
        run: vec!["npm ci".into(), "npm test".into()],
        resources: res,
        needs_network: net,
    }
}

/// Render for a tier.
fn render(tier: Tier, res: Resources, net: Network) -> Value {
    // The same commit and repository every time, so a test differs from another only in what it varies on purpose.
    let cfg = config();
    render_job(
        &JobContext {
            tier,
            rid: "rad:z3test",
            commit: "0123456789abcdef0123456789abcdef01234567",
            config: &cfg,
        },
        &job(res, net),
    )
}

/// The pod spec of a rendered Job.
fn pod(v: &Value) -> &Value {
    &v["spec"]["template"]["spec"]
}

/// The pod has no token, no host namespaces and never restarts.
#[test]
fn the_pod_has_no_service_account_token_no_host_access_and_never_restarts() {
    for tier in [Tier::Trusted, Tier::Sandboxed] {
        let v = render(tier, Resources::Small, Network::Mirrors);
        let p = pod(&v);
        assert_eq!(p["automountServiceAccountToken"], false);
        for f in ["hostNetwork", "hostPID", "hostIPC"] {
            assert_eq!(p[f], false, "{f}");
        }
        assert_eq!(p["restartPolicy"], "Never");
        assert_eq!(p["enableServiceLinks"], false);
        assert!(
            p.get("serviceAccountName").is_none(),
            "a job pod must run as the namespace default account with no token"
        );
    }
}

/// Every container runs non-root with a read-only root filesystem, no privilege escalation and no capabilities.
#[test]
fn every_container_is_non_root_read_only_unprivileged_and_drops_every_capability() {
    for tier in [Tier::Trusted, Tier::Sandboxed] {
        let v = render(tier, Resources::Small, Network::None);
        let p = pod(&v);
        let all: Vec<&Value> = p["initContainers"]
            .as_array()
            .unwrap()
            .iter()
            .chain(p["containers"].as_array().unwrap().iter())
            .collect();
        assert_eq!(all.len(), 2);
        for c in all {
            let sc = &c["securityContext"];
            assert_eq!(sc["allowPrivilegeEscalation"], false);
            assert_eq!(sc["privileged"], false);
            assert_eq!(sc["readOnlyRootFilesystem"], true);
            assert_eq!(sc["runAsNonRoot"], true);
            assert_eq!(sc["capabilities"]["drop"][0], "ALL");
            assert_eq!(sc["seccompProfile"]["type"], "RuntimeDefault");
        }
        assert_eq!(p["securityContext"]["runAsNonRoot"], true);
        assert_ne!(p["securityContext"]["runAsUser"], 0);
    }
}

/// The only volumes are two empty directories: no Secret, ConfigMap or host path.
#[test]
fn no_secret_no_configmap_no_hostpath_only_two_empty_directories() {
    let v = render(Tier::Trusted, Resources::Small, Network::Mirrors);
    let vols = pod(&v)["volumes"].as_array().unwrap();
    assert_eq!(vols.len(), 2);
    for vol in vols {
        assert!(vol.get("emptyDir").is_some(), "{vol}");
        for forbidden in [
            "secret",
            "configMap",
            "hostPath",
            "persistentVolumeClaim",
            "projected",
            "downwardAPI",
        ] {
            assert!(vol.get(forbidden).is_none(), "{forbidden}");
        }
    }
    let text = v.to_string();
    for forbidden in ["secretKeyRef", "configMapKeyRef", "envFrom", "valueFrom"] {
        assert!(!text.contains(forbidden), "{forbidden}");
    }
}

/// The Job has a deadline, no retries and a time-to-live after it finishes.
#[test]
fn the_job_is_bounded_in_time_attempts_and_lifetime() {
    for (res, secs) in [
        (Resources::Small, 1800),
        (Resources::Medium, 3600),
        (Resources::Large, 7200),
    ] {
        let v = render(Tier::Trusted, res, Network::None);
        assert_eq!(v["spec"]["activeDeadlineSeconds"], secs);
        assert_eq!(v["spec"]["backoffLimit"], 0);
        assert_eq!(v["spec"]["ttlSecondsAfterFinished"], 600);
    }
}

/// Requests and limits follow the resource class, and the priority class sits below production.
#[test]
fn resource_limits_follow_the_class_and_the_pod_runs_below_production() {
    let v = render(Tier::Trusted, Resources::Large, Network::None);
    let limits = &pod(&v)["containers"][0]["resources"]["limits"];
    assert_eq!(
        (limits["cpu"].as_str(), limits["memory"].as_str()),
        (Some("4"), Some("8Gi"))
    );
    assert!(limits["ephemeral-storage"].is_string());
    assert_eq!(pod(&v)["priorityClassName"], "ci-low");
}

/// The trusted tier runs in the jobs namespace with the node's default runtime.
#[test]
fn the_trusted_tier_runs_in_its_namespace_with_the_default_runtime() {
    let v = render(Tier::Trusted, Resources::Small, Network::Mirrors);
    assert_eq!(v["metadata"]["namespace"], "ci-jobs");
    assert!(pod(&v).get("runtimeClassName").is_none());
    assert_eq!(
        v["spec"]["template"]["metadata"]["labels"]["ci.meddleware/network"],
        "mirrors"
    );
}

/// The operator may name the runtime class of the delegates' jobs; the sandbox keeps its own and never takes it.
#[test]
fn the_operator_may_name_the_runtime_class_of_the_trusted_tier() {
    let cfg = Config::from_yaml(&format!(
        "allowed_images: [\"{IMAGE}\"]\njob_runtime_class: runc\n"
    ))
    .unwrap();
    let ctx = |tier| JobContext {
        tier,
        rid: "rad:z3test",
        commit: "0123456789abcdef0123456789abcdef01234567",
        config: &cfg,
    };
    let spec = job(Resources::Small, Network::None);
    let trusted = render_job(&ctx(Tier::Trusted), &spec);
    let sandboxed = render_job(&ctx(Tier::Sandboxed), &spec);
    assert_eq!(pod(&trusted)["runtimeClassName"], "runc");
    assert_eq!(pod(&sandboxed)["runtimeClassName"], "kata");
}

/// The sandbox tier has its own namespace, the VM-grade runtime and the no-network label.
#[test]
fn the_sandbox_has_its_namespace_a_vm_grade_runtime_and_never_the_network() {
    let v = render(Tier::Sandboxed, Resources::Small, Network::Mirrors);
    assert_eq!(v["metadata"]["namespace"], "ci-sandbox");
    assert_eq!(pod(&v)["runtimeClassName"], "kata");
    // The repository asked for the mirrors; the sandbox ignores it, and the label that opens egress in the trusted namespace is absent.
    assert_eq!(
        v["spec"]["template"]["metadata"]["labels"]["ci.meddleware/network"],
        "none"
    );
    assert_eq!(v["metadata"]["labels"]["ci.meddleware/tier"], "sandboxed");
}

/// The repository's shell lines run only inside the Job, and the source arrives on standard input.
#[test]
fn shell_lines_reach_the_shell_only_inside_the_job_and_the_source_comes_on_stdin() {
    let v = render(Tier::Trusted, Resources::Small, Network::None);
    let c = &pod(&v)["containers"][0];
    assert_eq!(c["command"][0], "/bin/sh");
    assert!(
        c["command"][2]
            .as_str()
            .unwrap()
            .starts_with("set -eu\nnpm ci\nnpm test")
    );
    let init = &pod(&v)["initContainers"][0];
    assert_eq!(init["stdin"], true);
    assert_eq!(init["stdinOnce"], true);
    assert_eq!(init["command"][2], "tar -x -C /work");
}

/// Job names are lower-case DNS labels within the length limit.
#[test]
fn names_are_dns_safe_and_short() {
    let n = job_name("0123456789abcdef0123456789abcdef01234567", "test");
    assert_eq!(n, "ci-0123456789-test");
    assert!(n.len() <= 63);
}

/// The `source_image` key (2026-12-18, 0.0.5): the init container gets its own pinned image, the job container is unchanged,
/// and an image that is not pinned by digest is refused at load time, never at run time.
/// The source container uses the dedicated image when one is configured, the first allowed image otherwise, and a tag-only one is refused.
#[test]
fn the_source_container_uses_its_own_image_when_configured() {
    let own = "registry.example/ci/source@sha256:fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
    let cfg = Config::from_yaml(&format!(
        "allowed_images: [\"{IMAGE}\"]\nsource_image: \"{own}\"\n"
    ))
    .unwrap();
    assert_eq!(cfg.source_image(), own);
    let v = render_job(
        &JobContext {
            tier: Tier::Trusted,
            rid: "rad:z3test",
            commit: "0123456789abcdef0123456789abcdef01234567",
            config: &cfg,
        },
        &job(Resources::Small, Network::None),
    );
    assert_eq!(pod(&v)["initContainers"][0]["image"], own);
    // The job's own container still runs the allowed image.
    assert_eq!(pod(&v)["containers"][0]["image"], IMAGE);
    assert_eq!(config().source_image(), IMAGE);
    assert!(
        Config::from_yaml(&format!(
            "allowed_images: [\"{IMAGE}\"]\nsource_image: \"registry.example/ci/source:latest\"\n"
        ))
        .is_err()
    );
}

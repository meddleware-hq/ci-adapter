//! The Kubernetes `Job` that runs one job of a repository's CI, hardened.
//!
//! Role: this is where isolation is decided, so every field is written out and tested. A job pod has no ServiceAccount token, no secrets, no host paths,
//! runs as a non-root user with every capability dropped and a read-only root file system, is killed at its deadline, and is deleted after ten minutes.
//! The sandboxed tier adds a VM-grade RuntimeClass and lives in its own namespace, where a NetworkPolicy denies all traffic; the trusted tier's namespace
//! allows only DNS and the package mirrors (those policies are manifests under `post-bootstrap/ci/`, not code: a Job cannot grant itself network).
//!
//! The source of the commit is not fetched by the pod. The init container `source` waits on its standard input for a tar stream that the adapter
//! attaches and writes (`git archive <commit>` from the node's storage), so the pod never reaches the repository, the node's storage or the network for it.
//!
//! Main exports: [`render_job`], [`JobContext`], [`job_name`].

use crate::classify::Tier;
use crate::config::Config;
use crate::spec::{JobSpec, Network, Resources};
use serde_json::{Value, json};

/// What the renderer needs besides the job itself.
#[derive(Debug, Clone)]
pub struct JobContext<'a> {
    /// The tier (decides namespace, runtime class and network).
    pub tier: Tier,
    /// The repository id (`rad:z…`), recorded as an annotation only.
    pub rid: &'a str,
    /// The commit, recorded as an annotation and in the name.
    pub commit: &'a str,
    /// The operator's settings.
    pub config: &'a Config,
}

/// CPU, memory and the deadline of a resource class: `(cpu, memory, seconds)`.
fn limits(r: Resources) -> (&'static str, &'static str, i64) {
    match r {
        Resources::Small => ("1", "2Gi", 30 * 60),
        Resources::Medium => ("2", "4Gi", 60 * 60),
        Resources::Large => ("4", "8Gi", 120 * 60),
    }
}

/// How long a Job of this resource class may run, in seconds (the Job's `activeDeadlineSeconds`).
pub fn deadline_seconds(r: Resources) -> u64 {
    limits(r).2.unsigned_abs()
}

/// The Job's name: `ci-<commit prefix>-<job name>` (a DNS label, at most 63 characters).
pub fn job_name(commit: &str, job: &str) -> String {
    let short: String = commit.chars().take(10).collect();
    format!("ci-{short}-{job}")
}

/// Render the Job for one job of a run. The result is a Kubernetes `batch/v1` `Job` as JSON, ready for the API.
pub fn render_job(ctx: &JobContext<'_>, job: &JobSpec) -> Value {
    // The resource class fixes the CPU and memory limits and how long the Job may run.
    let (cpu, memory, deadline) = limits(job.resources);
    // Only the sandbox tier differs: its own namespace, the VM-grade runtime and no network.
    let sandboxed = ctx.tier == Tier::Sandboxed;
    let namespace = if sandboxed {
        &ctx.config.sandbox_namespace
    } else {
        &ctx.config.jobs_namespace
    };
    // The name is stable per commit and job, so a retried trigger finds the same Job rather than making a second.
    let name = job_name(ctx.commit, &job.name);
    // A sandboxed job never has the network, whatever the repository asked for.
    let network = if sandboxed {
        Network::None
    } else {
        job.needs_network
    };
    // `set -eu` makes the first failing line fail the job; the lines themselves come from the repository and run only inside the pod.
    let script = format!("set -eu\n{}\n", job.run.join("\n"));
    // The pod template. Everything is written out, including the defaults, so a reader sees the whole isolation story in one place.
    let mut pod = json!({
        "automountServiceAccountToken": false,
        "restartPolicy": "Never",
        "enableServiceLinks": false,
        "hostNetwork": false,
        "hostPID": false,
        "hostIPC": false,
        // Below every production class, so on a one-node cluster the scheduler evicts CI before it evicts a service.
        "priorityClassName": "ci-low",
        "securityContext": {
            "runAsNonRoot": true,
            "runAsUser": 65532,
            "runAsGroup": 65532,
            "fsGroup": 65532,
            "seccompProfile": { "type": "RuntimeDefault" }
        },
        // The source is delivered on standard input by the adapter (see the module comment); the pod has no way to fetch it.
        "initContainers": [{
            "name": "source",
            "image": ctx.config.source_image(),
            "command": ["/bin/sh", "-ec", "tar -x -C /work"],
            "stdin": true,
            "stdinOnce": true,
            "securityContext": container_security(),
            "volumeMounts": [{ "name": "work", "mountPath": "/work" }]
        }],
        // The job itself: the repository's shell lines, in the image the operator allowed by digest.
        "containers": [{
            "name": "job",
            "image": job.image,
            "command": ["/bin/sh", "-c", script],
            "workingDir": "/work",
            "securityContext": container_security(),
            "resources": {
                "requests": { "cpu": "250m", "memory": "512Mi" },
                "limits": { "cpu": cpu, "memory": memory, "ephemeral-storage": "4Gi" }
            },
            "env": [{ "name": "CI", "value": "true" }, { "name": "HOME", "value": "/tmp" }],
            "volumeMounts": [
                { "name": "work", "mountPath": "/work" },
                { "name": "tmp", "mountPath": "/tmp" }
            ]
        }],
        // Scratch space only, size-limited; nothing from the node and nothing from the cluster is mounted.
        "volumes": [
            { "name": "work", "emptyDir": { "sizeLimit": "4Gi" } },
            { "name": "tmp", "emptyDir": { "sizeLimit": "1Gi" } }
        ]
    });
    // The VM-grade runtime is what contains hostile code: a kernel boundary the container runtime alone does not give.
    if sandboxed {
        pod["runtimeClassName"] = json!(ctx.config.sandbox_runtime_class);
    } else if let Some(class) = &ctx.config.job_runtime_class {
        // A delegate's job keeps the container runtime, but the operator may name which one (see `Config::job_runtime_class`).
        pod["runtimeClassName"] = json!(class);
    }
    // The Job wrapper: no retries, a deadline, and deletion ten minutes after it finishes.
    json!({
        "apiVersion": "batch/v1",
        "kind": "Job",
        "metadata": {
            "name": name,
            "namespace": namespace,
            "labels": {
                "app.kubernetes.io/name": "ci-job",
                "app.kubernetes.io/managed-by": "ci-adapter",
                "ci.meddleware/tier": if sandboxed { "sandboxed" } else { "trusted" },
                "ci.meddleware/network": if network == Network::Mirrors { "mirrors" } else { "none" }
            },
            "annotations": { "ci.meddleware/repository": ctx.rid, "ci.meddleware/commit": ctx.commit }
        },
        "spec": {
            "backoffLimit": 0,
            "activeDeadlineSeconds": deadline,
            "ttlSecondsAfterFinished": 600,
            "template": {
                "metadata": {
                    "labels": {
                        "app.kubernetes.io/name": "ci-job",
                        "ci.meddleware/tier": if sandboxed { "sandboxed" } else { "trusted" },
                        // The NetworkPolicy of the trusted namespace opens egress to the mirrors only for pods carrying this label.
                        "ci.meddleware/network": if network == Network::Mirrors { "mirrors" } else { "none" }
                    }
                },
                "spec": pod
            }
        }
    })
}

/// The container security context every container of a job gets.
fn container_security() -> Value {
    json!({
        "allowPrivilegeEscalation": false,
        "privileged": false,
        "readOnlyRootFilesystem": true,
        "runAsNonRoot": true,
        "capabilities": { "drop": ["ALL"] },
        "seccompProfile": { "type": "RuntimeDefault" }
    })
}

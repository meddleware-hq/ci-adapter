//! The adapter's own configuration: where jobs run and which images they may use.
//!
//! Role: read once at start from the YAML file named by `CI_ADAPTER_CONFIG`. Nothing in a repository's `.radicle/ci.yaml` can widen this: the repository
//! may ask for an image, but only one the operator listed here, by digest, is run.
//!
//! Main exports: [`Config`], [`Config::from_yaml`].

use serde::Deserialize;

/// Operator settings.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Config {
    /// Namespace of the hardened pods for delegates (`ci-jobs`).
    #[serde(default = "default_jobs_namespace")]
    pub jobs_namespace: String,
    /// Namespace of the sandboxed pods for approved strangers (`ci-sandbox`).
    #[serde(default = "default_sandbox_namespace")]
    pub sandbox_namespace: String,
    /// The RuntimeClass of the sandbox (`kata`; `gvisor` when Kata cannot be used).
    #[serde(default = "default_runtime_class")]
    pub sandbox_runtime_class: String,
    /// The RuntimeClass of the delegates' ordinary jobs; unset, the node's default runtime is used. The live node's default (`crun`) runs containers under a stacked
    /// AppArmor profile that refuses a process the signal it sends to its own child (a test that stops a subprocess fails with `permission denied`), so the operator names `runc` there.
    #[serde(default)]
    pub job_runtime_class: Option<String>,
    /// Images a job may use, each `registry/path@sha256:<64 hex>`. A job naming anything else is refused.
    pub allowed_images: Vec<String>,
    /// The image of the `source` init container, which unpacks the commit's tar from standard input: digest-pinned, with `sh` and `tar`, and nothing else it needs.
    /// When unset the first allowed image is used, which then has to carry both programs; a dedicated small image keeps that choice out of the jobs' menu.
    #[serde(default)]
    pub source_image: Option<String>,
    /// The Radicle home (`RAD_HOME`) whose `storage/` holds the repositories; needed to read `.radicle/ci.yaml` and to archive the commit.
    #[serde(default)]
    pub radicle_home: Option<String>,
    /// Where a finished job's log is written, one `<job name>.log` file each (the broker's report page serves this directory); no log is kept when unset.
    #[serde(default)]
    pub log_dir: Option<String>,
    /// The page that shows a run, without the run id: the broker is told `<info_base_url>/<run id>` as the run's `info_url`.
    #[serde(default)]
    pub info_base_url: Option<String>,
    /// The `rad` program that reads patch operation logs (default `rad` on `PATH`); used only when `radicle_home` is set.
    #[serde(default = "default_rad")]
    pub rad_path: String,
}

/// The `rad` program when the configuration does not name one.
fn default_rad() -> String {
    "rad".into()
}

/// The namespace for a delegate's jobs unless the operator names another (ADR-0017).
fn default_jobs_namespace() -> String {
    "ci-jobs".into()
}
/// The namespace for approved foreign code unless the operator names another.
fn default_sandbox_namespace() -> String {
    "ci-sandbox".into()
}
/// The VM-grade runtime class for sandboxed jobs (Kata Containers; D159).
fn default_runtime_class() -> String {
    "kata".into()
}

impl Config {
    /// The image that runs the `source` init container: the dedicated one when configured, otherwise the first allowed image.
    #[must_use]
    pub fn source_image(&self) -> &str {
        self.source_image
            .as_deref()
            .unwrap_or(&self.allowed_images[0])
    }

    /// Parse the YAML, checking that every allowed image is pinned by digest.
    ///
    /// # Errors
    /// A message naming the problem (never the file's contents).
    pub fn from_yaml(text: &str) -> Result<Self, String> {
        let cfg: Config = crate::spec::from_yaml(text, "the adapter configuration")?;
        for (n, image) in cfg.allowed_images.iter().enumerate() {
            if !crate::spec::is_digest_pinned(image) {
                return Err(format!(
                    "allowed image {} is not pinned by sha256 digest",
                    n + 1
                ));
            }
        }
        if let Some(image) = &cfg.source_image
            && !crate::spec::is_digest_pinned(image)
        {
            return Err("the source image is not pinned by sha256 digest".into());
        }
        if cfg.allowed_images.is_empty() {
            return Err("allowed_images is empty: no job could run".into());
        }
        Ok(cfg)
    }
}
